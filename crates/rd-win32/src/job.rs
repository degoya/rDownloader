//! A started program and every program it starts, ended together (RD-1560-05).

use std::ffi::c_void;
use std::io;

use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
use windows::core::PCWSTR;

use crate::handle::Handle;

/// A job object that holds one started process and, from then on, every process it starts.
///
/// Killing a process on Windows ends that process only: an ffmpeg that yt-dlp started, or the
/// programs a user's batch script runs, kept running after a stop. A process in a job hands the
/// job down to every process it starts, so [`Self::terminate`] ends the whole tree. The job is
/// created with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: dropping the last handle - this value, or
/// the service ending in any way - ends whatever is still in it.
///
/// Windows has nested jobs since Windows 8, so a service that itself runs in a job (a service
/// manager, a terminal) can still place its children in one of their own.
pub struct KillJob(Handle);

// SAFETY: a kernel handle belongs to the process, not to the thread that opened it; the job calls
// made through it (assign, query, terminate, close) may come from any thread, and `&self` methods
// change nothing but the kernel object, which serializes them itself. A `ProcessTree` holding
// this value is moved across the runtime's threads inside async tasks.
unsafe impl Send for KillJob {}
// SAFETY: see `Send` above; no method mutates the Rust value through `&self`.
unsafe impl Sync for KillJob {}

impl std::fmt::Debug for KillJob {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("KillJob")
    }
}

impl KillJob {
    /// Creates a job and puts the running process `pid` in it.
    ///
    /// A process the caller started and has not yet waited for keeps its id, so `pid` names that
    /// process and no other. What it started before this call is not in the job; the caller
    /// assigns right after the start, before the program has had time to start much.
    ///
    /// # Errors
    ///
    /// When the job cannot be created or configured, or the process cannot be opened or
    /// assigned (it has already ended, or a job it is in forbids nesting).
    pub fn holding(pid: u32) -> io::Result<Self> {
        // SAFETY: no security attributes (the handle is not inherited) and no name; the handle
        // returned is handed to `Handle`, which closes it.
        let job = Handle(unsafe { CreateJobObjectW(None, PCWSTR::null()) }?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
            .map_err(io::Error::other)?;
        // SAFETY: `job` is the open job handle created above; the pointer and size describe
        // `limits`, which lives over the call and is only read.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast::<c_void>(),
                size,
            )
        }?;
        // SAFETY: no pointers; the handle returned is handed to `Handle`, which closes it.
        let process =
            Handle(unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) }?);
        // SAFETY: both handles are open and owned above; neither is closed by the call.
        unsafe { AssignProcessToJobObject(job.0, process.0) }?;
        Ok(Self(job))
    }

    /// Ends every process in the job.
    ///
    /// # Errors
    ///
    /// When Windows refuses; a job whose processes have all ended is not an error.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the job handle is open for as long as `self` lives.
        unsafe { TerminateJobObject(self.0.0, 1) }?;
        Ok(())
    }

    /// How many processes in the job are still running.
    ///
    /// # Errors
    ///
    /// When Windows refuses the query.
    pub fn active_processes(&self) -> io::Result<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let size = u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
            .map_err(io::Error::other)?;
        // SAFETY: the job handle is open; the pointer and size describe `accounting`, which
        // lives over the call and is written by it; no returned length is asked for.
        unsafe {
            QueryInformationJobObject(
                Some(self.0.0),
                JobObjectBasicAccountingInformation,
                (&raw mut accounting).cast::<c_void>(),
                size,
                None,
            )
        }?;
        Ok(accounting.ActiveProcesses)
    }
}
