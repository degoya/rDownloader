//! Platform adapters for standby, shutdown and the network/battery context.
//!
//! Every capability is probed rather than assumed: where a platform cannot do something,
//! the matrix says so and the UI disables it, instead of the service accepting a setting it
//! will silently fail to honour. This mirrors how the torrent interface binding is handled.

use async_trait::async_trait;
use serde::Serialize;
use utoipa::ToSchema;

/// What the machine underneath can actually do.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, ToSchema)]
pub struct PowerCapabilities {
    pub standby: bool,
    pub shutdown: bool,
    /// Whether battery state can be read at all.
    pub battery: bool,
    /// Whether the connection can be told to be metered.
    pub metered: bool,
    /// Whether the machine can be kept awake while work is in flight.
    pub inhibit_standby: bool,
    /// Whether the display can be kept awake as well.
    pub inhibit_display: bool,
}

/// The live power and network context; `None` means "cannot tell on this platform".
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, ToSchema)]
pub struct PowerState {
    pub on_battery: Option<bool>,
    pub metered: Option<bool>,
}

/// Holds a platform sleep inhibition for exactly as long as it is alive.
///
/// Releasing is tied to the value being dropped rather than to an explicit call, so a panic
/// or an early return cannot leave a machine permanently awake.
/// Anything whose `Drop` ends an inhibition.
///
/// Blanket-implemented, so an adapter hands over whatever it happens to hold — a helper
/// process, a thread on Windows, a counter in a test — without this module knowing what.
pub trait Held: Send + Sync + std::fmt::Debug {}
impl<T: Send + Sync + std::fmt::Debug> Held for T {}

/// Holds a platform sleep inhibition for exactly as long as it is alive.
///
/// Linux and macOS hold a helper process started as a [`rd_files::ProcessTree`] (RD-1560-05),
/// whose end releases the inhibition, also when the service is killed outright. Windows holds a thread of this process
/// (`rd_win32::ExecutionStateHold`): its flag is per thread and ends with the process.
#[derive(Debug)]
pub struct Inhibition {
    /// Never read: the value is held, not talked to, and releasing is its `Drop`.
    _held: Option<Box<dyn Held>>,
    /// The helper that holds the inhibition, where a process does.
    helper: Option<rd_files::ProcessTree>,
}

impl Inhibition {
    #[must_use]
    pub fn holding(held: impl Held + 'static) -> Self {
        Self {
            _held: Some(Box::new(held)),
            helper: None,
        }
    }

    /// An inhibition a helper process holds. The helper starts before the platform has answered
    /// it, and ends when it is refused, so [`PowerService`](crate::PowerService) asks whether it
    /// still runs (RD-1650-21).
    #[must_use]
    pub fn by_helper(helper: rd_files::ProcessTree) -> Self {
        Self {
            _held: None,
            helper: Some(helper),
        }
    }

    /// How the helper ended, when it has; `None` while the inhibition stands.
    pub(crate) fn ended(&mut self) -> Option<String> {
        match self.helper.as_mut()?.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(status.to_string()),
            Err(error) => Some(error.to_string()),
        }
    }
}

#[async_trait]
pub trait PowerAdapter: Send + Sync + std::fmt::Debug {
    fn capabilities(&self) -> PowerCapabilities;
    async fn state(&self) -> PowerState;
    async fn standby(&self) -> anyhow::Result<()>;
    async fn shutdown(&self) -> anyhow::Result<()>;

    /// Asks the platform to stay awake until the returned value is dropped.
    ///
    /// `display` additionally keeps the screen on, which is a separate wish: a download does
    /// not need a lit screen, but somebody watching progress on a media box does.
    async fn inhibit(&self, display: bool) -> anyhow::Result<Inhibition> {
        let _ = display;
        anyhow::bail!("keeping this machine awake is not supported")
    }
}

/// An adapter that can do nothing; used where a platform is not supported and in tests.
#[derive(Debug, Default)]
pub struct UnsupportedAdapter;

#[async_trait]
impl PowerAdapter for UnsupportedAdapter {
    fn capabilities(&self) -> PowerCapabilities {
        PowerCapabilities::default()
    }

    async fn state(&self) -> PowerState {
        PowerState::default()
    }

    async fn standby(&self) -> anyhow::Result<()> {
        anyhow::bail!("standby is not supported on this platform")
    }

    async fn shutdown(&self) -> anyhow::Result<()> {
        anyhow::bail!("shutdown is not supported on this platform")
    }
}

/// How long a platform helper may take before its answer is abandoned.
///
/// Every one of these is a local query or a D-Bus request that answers in milliseconds when
/// the daemon is healthy, so the cap only ever fires on a wedged one.
const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Runs a command and turns a non-zero exit into an error carrying its stderr.
///
/// Bounded, because `metered()` runs this while a pause setting is on: a NetworkManager whose
/// D-Bus never answers used to make `PowerService::refresh_state` await forever, which stops
/// power and quiet-hours supervision outright with nothing in the log to say why. A timeout
/// is reported as a failed probe, the same as any other error, so a caller that cannot tell
/// reports "cannot tell" rather than hanging.
///
/// Started as a [`rd_files::ProcessTree`] (RD-1560-05): the timed-out future drops the tree, and
/// with it the helper and whatever it started, instead of the helper alone.
pub(crate) async fn run(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
) -> anyhow::Result<String> {
    let program = std::path::Path::new(program.as_ref());
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut tree = rd_files::ProcessTree::spawn(&mut command)?;
    let Ok(output) = tokio::time::timeout(COMMAND_TIMEOUT, collect(&mut tree)).await else {
        let seconds = COMMAND_TIMEOUT.as_secs();
        tracing::warn!(
            program = %program.display(),
            seconds,
            "a platform helper did not answer in time"
        );
        anyhow::bail!(
            "{} did not answer within {seconds} seconds",
            program.display()
        );
    };
    let (status, stdout, stderr) = output?;
    if !status.success() {
        anyhow::bail!(
            "{} exited with {status}: {}",
            program.display(),
            String::from_utf8_lossy(&stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Reads both pipes to their end beside the wait, so a helper never blocks on a full one.
async fn collect(
    tree: &mut rd_files::ProcessTree,
) -> std::io::Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)> {
    use tokio::io::AsyncReadExt as _;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut out = tree.take_stdout();
    let mut err = tree.take_stderr();
    let read_out = async {
        match out.as_mut() {
            Some(pipe) => pipe.read_to_end(&mut stdout).await.map(|_| ()),
            None => Ok(()),
        }
    };
    let read_err = async {
        match err.as_mut() {
            Some(pipe) => pipe.read_to_end(&mut stderr).await.map(|_| ()),
            None => Ok(()),
        }
    };
    let (status, read_out, read_err) = tokio::join!(tree.wait(), read_out, read_err);
    read_out?;
    read_err?;
    Ok((status?, stdout, stderr))
}

/// The adapter for the platform this build runs on.
#[must_use]
pub fn platform_adapter() -> std::sync::Arc<dyn PowerAdapter> {
    #[cfg(target_os = "linux")]
    {
        std::sync::Arc::new(crate::linux::LinuxAdapter::probe())
    }
    #[cfg(target_os = "windows")]
    {
        std::sync::Arc::new(crate::windows::WindowsAdapter)
    }
    #[cfg(target_os = "macos")]
    {
        std::sync::Arc::new(crate::macos::MacosAdapter)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        std::sync::Arc::new(UnsupportedAdapter)
    }
}
