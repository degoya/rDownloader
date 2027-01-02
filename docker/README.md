# rDownloader in Docker

The container image is the whole service: REST API, web interface, scheduler and every
transport. It does not contain the desktop capture agent — for Click'n'Load and clipboard
capture on a headless setup, use the [browser extension](../extension/README.md) instead.

Images are published for `linux/amd64` and `linux/arm64`, signed with cosign, and carry an SBOM of
the Debian and Python packages and build provenance; the program's own crates are in the release's
`rdownloader.spdx.json`. Each holds the same `rdownloader` binary as that release's Linux tarball
for its architecture, on `debian:trixie-slim`.

**The image is the way to run rDownloader on an older Linux.** The native Linux binaries
(`rdownloader-linux-x86_64.tar.gz`, `rdownloader-linux-aarch64.tar.gz`) are built on Ubuntu 24.04
and need glibc 2.39 or newer: Ubuntu 24.04+, Debian 13, current Fedora and Arch. On Debian 12 and
Raspberry Pi OS bookworm (glibc 2.36) they do not start (`GLIBC_2.39 not found`); the image
carries its own glibc and runs there, on a Raspberry Pi with a 64-bit OS as well (`linux/arm64`).

## Quick start

```bash
docker compose -f docker/compose.yml up -d
```

Then open <http://127.0.0.1:8710> and work through the setup wizard: an administrator password,
at least one storage root, and a category.

**The first start takes about a minute.** The service installs the bundled plugins that need no
account (the setup wizard's *Your services* step installs the rest you choose; set
`RDOWNLOADER_INSTALL_ALL_BUNDLED_PLUGINS=true` for all of them),
loads the resolver components and the intake parsers before it begins listening. That is why the
health check has a 90-second start period. `docker logs -f rdownloader` shows the progress; the
line to wait for is `rDownloader listening`.

## Running the published image

```bash
docker run -d --name rdownloader --restart unless-stopped --stop-timeout 70 \
  -p 127.0.0.1:8710:8710 \
  -v rdownloader-config:/config \
  -v /srv/downloads:/downloads \
  -v /srv/media/movies:/media/movies \
  -e PUID=1000 -e PGID=1000 -e TZ=Europe/Berlin \
  ghcr.io/<owner>/rdownloader:latest
```

Verify the signature before you trust it:

```bash
cosign verify ghcr.io/<owner>/rdownloader:latest \
  --certificate-identity-regexp 'https://github.com/<owner>/rdownloader/.*' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

## Restarting from the interface

A plugin installed or updated runs from the next start, and rDownloader offers *Restart now*
(Settings → System → Updates, or by itself with *Restart when needed*). In a container it does not
start itself again: it stops gracefully and ends with **exit code 75**, and the container's
restart policy starts it again — `restart: unless-stopped` in `compose.yml`, `--restart
unless-stopped` above. A container started without a restart policy stays stopped after such a
restart; start it with `docker start rdownloader`. Exit code 75 is only ever this restart; a stop
you ask for (`docker stop`) ends with 0 and stays stopped.

## Updating from the interface

*Update now* under Settings → System → Updates can update the container, once you have set up a small
helper on the machine that runs Docker. rDownloader itself never gets access to Docker. It leaves a
note with an id, the time and the version in a folder; the helper, a shell script of yours, sees it
within a minute, runs the steps set down on your machine and writes back how it went. Without the
helper nothing changes: the page shows the command to run.

> **First of all:** the helper, its settings, your `compose.yml`, `.env` and your own update script
> must not lie in a folder the container can write to, `./config` for example. Whoever can change
> them decides what runs on your machine. The helper checks this before every run and refuses
> otherwise. Never mount the Docker socket into the container for updates.

It needs `docker`, `flock` and `timeout`, a published image of 1.76 or newer, and a schedule that can
start something every minute. Docker Desktop is not supported. It is tested with Docker Compose on
Linux, **not yet on a real NAS**: whether a Synology, QNAP or Unraid device brings `flock` and a schedule
that runs every minute shows in steps 4 and 5.

1. Take the script out of the image, as root, into a folder only root can change:

   ```bash
   mkdir -p /opt/rdownloader-update && cd /opt/rdownloader-update
   docker pull ghcr.io/degoya/rdownloader:latest
   docker run --rm --entrypoint cat ghcr.io/degoya/rdownloader:latest \
     /usr/local/share/rdownloader/rdownloader-update-helper.sh > new.sh &&
     chmod 755 new.sh && mv new.sh rdownloader-update-helper.sh
   ./rdownloader-update-helper.sh setup 1000:1000   # the container's PUID and PGID
   ```

2. Look through `helper.conf`. `CONTAINER` is the container's name.
3. Mount the two folders, the second one read-only, and recreate the container with
   `docker compose up -d`:

   ```yaml
       volumes:
         - /opt/rdownloader-update/request:/update/request
         - /opt/rdownloader-update/status:/update/status:ro
   ```

4. `./rdownloader-update-helper.sh check` says whether everything is in order, or what is not.
5. Let `rdownloader-update-helper.sh run` start every minute, as root. With cron (`crontab -e`):

   ```cron
   * * * * * /opt/rdownloader-update/rdownloader-update-helper.sh run
   ```

   With systemd, a service with `Type=oneshot` and a timer with
   `OnCalendar=minutely`. On a NAS, its task scheduler.

**What it does** with `MODE=compose`: loads the image while the old version runs, checks that it holds
at least the wanted version, keeps the old image as `rdownloader-previous:kept`, recreates this one
service, and waits up to ten minutes until it is healthy. If it is not, the old image comes back, and
that version is not tried again (`private/failed` lists it). Where the new version has another
database schema, the helper does not go back by itself: the old version could not open the database.
rDownloader writes a backup before every update into `/config/pre-update`. A `docker compose up` that
would do more than change the image is refused: the settings have to be the ones the container was
made with, so variables belong into `.env`, not into your shell. `include`, `extends`, and an
`env_file` or secret in a folder the container can write to are refused as well. Other containers are never
touched, and a fixed version in the Compose file is reported, not changed.

**Old images:** after an update that worked, the helper removes the image it had kept for the update
before, so one old image stays. It removes only that one, never by force, and not when it has a name or a
container. `REMOVE_OLD=no` in `helper.conf` leaves it. Images from before the helper, or left by a script
of your own, stay until you remove them. The first command lists those of rDownloader that have no name any
more; the second removes them, after asking, unless a container uses them:

```bash
docker image ls --filter dangling=true --filter label=org.opencontainers.image.title=rDownloader
docker image prune --filter label=org.opencontainers.image.title=rDownloader
```

**Going back by hand**, after a new version that changed the database does not start:

1. `docker compose stop rdownloader`
2. In `/config/pre-migration` find the copy of this update, for example
   `rdownloader-0170-to-0171-20270110T130512345Z.sqlite3`. The first two numbers are states of the
   database, not versions of rDownloader; what counts is the date and time at the end, in UTC: it has to be
   after you started this update. **Without such a copy the new version has not changed the database:
   leave it alone and go on with step 3.** Otherwise move
   `rdownloader.sqlite3`, `rdownloader.sqlite3-wal` and `rdownloader.sqlite3-shm` out of `/config` into a
   folder of their own, then put the copy there as `rdownloader.sqlite3`, with the same owner.
3. Enter `image: rdownloader-previous:kept` in the Compose file, and `docker compose up -d`.
4. Go back to your usual image once a newer version is out.

**Your own script:** `MODE=script` and `SCRIPT=/full/path` run it instead, without arguments and for at
most 45 minutes. It has to end with 0. Going back is then up to the script.

**An update that already runs every day** and the button must not run at once. Two ways:

- Recommended: start the daily update under the helper's lock. It then waits for the button's update
  to end, and the other way round. Only the line in your schedule changes:

  ```cron
  0 5 * * * flock /opt/rdownloader-update/private/update.lock /root/update-rdownloader.sh
  ```

  Where `flock` knows `-w` (`flock --help`), `flock -w 3600 …` gives up after an hour. Your script must not
  leave a program running in the background: it would keep the lock.

- Without any change: `DAILY_AT=05:00` in `helper.conf`. The helper then starts nothing for an hour
  before and after. A daily update that takes longer than an hour can still overlap.

**Limits:** a note counts for ten minutes and once; there are fifteen minutes between two updates, and
six updates in a day at most. The button needs a signed-in session and the password; API tokens and
MCP cannot use it, and with the sign-in switched off it is not there. What the script prints stays
on your machine, in `private/log`.

**Rootless Docker:** the container needs `PUID=0`, `PGID=0` and `RDOWNLOADER_ALLOW_ROOT=1`; user 0 in
there is your own user. The helper then runs as you, from your own crontab.

**After an update of rDownloader** the page may say that the helper does not fit any more. Take the
script out of the image again, as in step 1; your settings stay.

## Stopping

`docker stop` asks rDownloader to stop, and it saves the queue and the running transfers first,
which takes a minute at most. Docker by itself ends a container after ten seconds, so
`compose.yml` sets `stop_grace_period: 70s` and the command above `--stop-timeout 70`; keep that in
your own setup. A stop cut short loses no finished file, but a transfer may repeat its last part.

## Volumes and paths

| Path | What it holds | Back up |
| --- | --- | --- |
| `/config` | SQLite database, installed plugins, encrypted credentials, `vendor/` | **Yes** |
| `/downloads` | Fallback destination for a download without a category | Your call |

### Mount every path you use as a storage root

This is the one mistake that costs data, so it is worth being explicit about.

`/downloads` is **not** hard-wired. It is only the fallback destination the scheduler uses when
a download has no category. Storage roots are free absolute paths, and you are meant to have
several — `/media/movies`, `/media/series`, `/media/music`.

If you configure a storage root at a path that is **not** mounted, the directory is created
inside the container's writable layer. Downloads run normally, everything looks healthy, and all
of it is deleted the moment the container is removed or recreated — which includes every image
update.

rDownloader detects this and says so: such a root gets a **NOT PERSISTENT** badge in
*Settings → Routing*, an explanation above the form, and a note on the readiness card in
*Settings → System*. It is a warning, not a refusal, so a deliberate throwaway setup still
works. But if you see that badge, fix the mount before you download anything you want to keep.

**Mount `/downloads` too, even if you do not plan to use it.** The image declares it as a volume, so
without a mount of yours Docker creates an anonymous one at every new container. Downloads without a
category land there, the next container starts with an empty one, and no badge warns you: for
rDownloader it is a mounted volume like any other.

So: for every storage root you intend to configure, add a volume first.

```yaml
volumes:
  - ./config:/config
  - /srv/downloads:/downloads
  - /srv/media/movies:/media/movies
  - /srv/media/series:/media/series
```

Then create the storage roots inside the application pointing at `/media/movies` and
`/media/series`.

## PUID, PGID and file ownership

A bind mount belongs to a user on the host. Unless the user inside the container has the same
numeric id, every write into it fails.

Find your ids on the host and pass them in:

```bash
id -u   # -> PUID
id -g   # -> PGID
```

The entrypoint starts as root, adopts those ids, and drops to that user with `gosu` before the
service starts. This is the same convention Sonarr, Radarr and the linuxserver images use.

Both have to be numeric ids greater than 0; anything else stops the container before an id is
changed, with the reason in `docker logs`. `PUID=0` or `PGID=0` would run the service as root, so
it starts only together with `RDOWNLOADER_ALLOW_ROOT=1`, when that is what you mean.

Two consequences worth knowing:

- **Mounted folders are not chowned recursively.** `/config` is taken over outright, because it
  is small. `/downloads` gets only the mount point itself — enough for a fresh named volume to
  be writable, without walking a NAS share with terabytes on it, which would add minutes to
  every start. Files already inside keep their owner. For any *additional* mount such as
  `/media/movies`, nothing is changed at all: make sure it is writable by `PUID:PGID` on the
  host, which it usually already is, since it is your own folder.
- **The container starts with a reduced capability set.** `compose.yml` drops every capability
  and adds back only `CHOWN`, `DAC_OVERRIDE`, `SETUID` and `SETGID`, which the entrypoint needs
  as root to adopt PUID/PGID, and sets `no-new-privileges`; `gosu` is not a setuid binary, so
  the drop to `PUID:PGID` works with it. If you would rather never run as root, set
  `user: "1000:1000"` in compose instead. The entrypoint notices it is already unprivileged and
  starts the service directly. In that case use **bind mounts, not named volumes**, for `/config`: Docker
  initialises a fresh named volume with the image's ownership (uid 10001), which your overridden
  user then cannot write to.

## Time zone

`TZ` is the clock of the service itself and defaults to `UTC`. Automations that run at a time,
subscriptions with a cron schedule, and the time and date in notifications follow it, so set it to
your own zone:

```yaml
environment:
  TZ: "Europe/Berlin"
```

Bandwidth windows, quiet hours, the reconnect window, the time spans of a package and the window for
automatic updates do **not** follow `TZ`. They are read in the time zone set under *Settings →
Bandwidth*: the one chosen at the first setup, your browser's unless you change it there, otherwise
`Europe/Berlin`. The full backup and each stream schedule have a time zone of their own.

## Log level

How much the service logs — error, warning, info (the default) or debug — is set in the
interface, under *Settings › System* or on the *Logs* page, and holds from the next line without
restarting the container; *Debug for a while* there puts one area on debug for 15, 30 or 60
minutes. Setting `RUST_LOG` in the container's environment overrides both for as long as the
container runs with it, and the interface then names the value and locks its controls:

```yaml
environment:
  RUST_LOG: "rdownloader=info,rd_=info,rd_usenet=debug"
```

Leave it unset unless a support request asks for a filter the interface does not offer.

## External tools in the image

The image ships the helper binaries the service shells out to, so media downloads, streams,
galleries, unpacking, PAR2 repair and Apprise notifications work out of the box:

| Tool | Source | Licence | Used for |
| --- | --- | --- | --- |
| `ffmpeg`, `ffprobe` | Debian | GPL-2.0-or-later (Debian's build) | Merging and converting media, probing formats |
| `yt-dlp` | pip, pinned | Unlicense | Media downloads |
| `streamlink` | pip, pinned | BSD-2-Clause | Live streams |
| `gallery-dl` | pip, pinned | GPL-2.0-only | Galleries |
| `apprise` | pip, pinned | BSD-2-Clause | Notifications to Telegram, Discord, Matrix, ntfy and the like |
| `7z` (7-Zip) | Debian `7zip` | LGPL-2.1-or-later, parts BSD-3-Clause | Unpacking |
| RAR codec for `7z` | Debian non-free `7zip-rar` | unRAR licence | Extracting RAR, RAR5 included |
| `par2` | Debian | GPL-2.0-or-later | Usenet PAR2 verification and repair |

The pip tools bring Python packages of their own, among them `certifi` (MPL-2.0), which carries
the root certificates, and `pycountry` (LGPL-2.1-only), which Streamlink uses. The image build fails
when one of them declares a licence that [python-licences.py](python-licences.py) does not allow.

**Licence texts and source code.** The texts are in the image:

| Part | Where in the image |
| --- | --- |
| rDownloader (GPL-3.0-or-later) | `/usr/share/doc/rdownloader/LICENSE` |
| What rDownloader and its plugins contain of others | `/usr/share/doc/rdownloader/THIRD-PARTY-NOTICES.txt` |
| The Debian packages | `/usr/share/doc/<package>/copyright` |
| The Python packages | `/usr/share/doc/rdownloader/python/<package>/` |

`/usr/share/doc/rdownloader/SOURCES.txt` ([in the repository](SOURCES.txt)) says where the source
code of exactly the installed versions is offered: rDownloader's at the Git tag of its version, the
Debian packages' at <https://snapshot.debian.org>, the Python packages' as source distributions at
<https://pypi.org>. `docker exec rdownloader cat /usr/share/doc/rdownloader/SOURCES.txt` shows it;
the interface lists the same programs under *Settings → About rDownloader → Licenses*. That wording
is a draft no lawyer has reviewed.

**RAR is extract only.** Debian builds 7-Zip without the RAR codec, because the codec is under
the unRAR licence, which allows extracting RAR archives but forbids using the code to create
them or to re-create the RAR compression algorithm. The image therefore enables Debian's
`non-free` component for exactly one package, `7zip-rar`, which plugs that codec into `7z`; the
image build fails if `7z` does not list the RAR5 codec afterwards. Nothing in the image can
create a RAR archive. `unrar` itself is not included — `7z` covers RAR5, and Debian's
`unrar-free` cannot read it.

The pinned versions are visible under *Settings → Tools*, together with where each
binary was found. **yt-dlp ages fast** — sites break and a fix lands within days. To run a newer
one without waiting for a new image, drop it into the vendor folder, which is searched before
`PATH`:

```bash
docker exec rdownloader mkdir -p /config/vendor
# copy your own yt-dlp into ./config/vendor on the host
```

`rclone` is not in the image. If you use the upload storage plugin, mount or copy an `rclone`
binary into `/config/vendor` the same way.

## Scanning packages with ClamAV

rDownloader can hand every finished package to a `clamd` before it counts as finished, uploads
or runs a plugin step or your script (Settings > Post-processing > *Scan packages for malware*).
The scanner is not in the rDownloader image: run the official `clamav/clamav` image beside it —
`compose.yml` has the service commented out — and enter `clamav:3310` as the clamd address. Only
the bytes of the package's files go to that address, nothing else and nowhere else.

- A finding fails the package and stops everything after the scan; the files stay where they
  are. A clamd that cannot be reached is a warning on the package's scan step, and the package
  carries on.
- clamd refuses a stream longer than its `StreamMaxLength` (25 MiB by default), and rDownloader
  does not send a file larger than its own scan limit (also 25 MiB by default). To scan larger
  files, raise both: mount a `clamd.conf` with a larger `StreamMaxLength` into the container
  (`/etc/clamav/clamd.conf`) and set the same limit in the settings.
- Mount `/var/lib/clamav` so the signature database survives a restart instead of being
  downloaded again.

The CI checks the scan against `clamav/clamav:1.5.4`.

## Setting it up on a Synology NAS

DSM 7.2 or newer, using **Container Manager** (called Docker on older DSM versions).

### 1. Prepare the folders

In *File Station*, create the folders you will mount. A typical layout:

```
/volume1/docker/rdownloader/config
/volume1/downloads
/volume1/media/movies
/volume1/media/series
```

### 2. Find the user ids

Enable SSH in *Control Panel → Terminal & SNMP*, log in, and run:

```bash
id -u your-dsm-user   # PUID
id -g your-dsm-user   # PGID
```

On DSM the first user is usually `1026`, and the `users` group is `100`. Do **not** guess —
wrong ids are the single most common reason downloads fail with permission errors on a Synology.

Make sure that user can write the folders: *File Station → right-click the folder →
Properties → Permission*.

### 3. Create the container

*Container Manager → Project → Create*, choose the folder
`/volume1/docker/rdownloader`, and paste this as the compose file:

```yaml
services:
  rdownloader:
    image: ghcr.io/<owner>/rdownloader:latest
    container_name: rdownloader
    restart: unless-stopped
    ports:
      - "8710:8710"
    volumes:
      - /volume1/docker/rdownloader/config:/config
      - /volume1/downloads:/downloads
      - /volume1/media/movies:/media/movies
      - /volume1/media/series:/media/series
    environment:
      PUID: "1026"
      PGID: "100"
      TZ: "Europe/Berlin"
```

Adjust `PUID`, `PGID` and the paths to what step 2 gave you.

### 4. First start

Open `http://<nas-ip>:8710`. Give it a minute — the plugin installation on NAS hardware is
noticeably slower than on a workstation, and Container Manager may show the container as
unhealthy until the start period is over.

In the wizard, create your storage roots at **`/media/movies` and `/media/series`** — the paths
*inside* the container, not the DSM paths. If you type a DSM path such as
`/volume1/media/movies`, it is not mounted inside the container, and rDownloader will badge it
**NOT PERSISTENT**: it would write into the container layer and lose everything on the next
image update.

### 5. Reaching it from outside

Do not forward port 8710 in your router. Use the DSM reverse proxy instead
(*Control Panel → Login Portal → Advanced → Reverse Proxy*), point a hostname at
`localhost:8710`, and give it a certificate from *Control Panel → Security → Certificate*. That
way the connection is encrypted and DSM handles the certificate renewal.

Then enter that hostname as the external URL under *Settings → Security*
(`https://rd.example.com`): rDownloader answers only to names it knows, see
[Host names](#host-names) below.

### Synology notes

- **Ports below 1024 are taken by DSM.** 8710 is free; if it clashes with something else, change
  the left-hand side of the port mapping only.
- **Btrfs snapshots of `/volume1/docker` will include the SQLite database.** That is fine for a
  stopped container; for a running one, use the application's own backup under
  *Settings → Backup* instead.
- **The capture agent does not run on the NAS.** Use the browser extension for link capture and
  pair it with a capture token from
  *Settings → Clients & API → Browser*.

## Unraid and TrueNAS

**Unraid.** [`packaging/unraid/rdownloader.xml`](../packaging/unraid/rdownloader.xml) is a
template for *Docker → Add Container*: copy it to `/boot/config/plugins/dockerMan/templates-user/`
on the flash drive (or add its raw address as a template repository) and pick *rdownloader* from
the template list. It maps `/config` to `/mnt/user/appdata/rdownloader`, `/downloads` and a
`/media` share, and sets `PUID=99`/`PGID=100`, Unraid's `nobody:users`, which own the shares.
Create the storage roots at `/media/…` inside the application, and add one more path to the
container for every further share you download into — the [rule above](#mount-every-path-you-use-as-a-storage-root)
holds here as everywhere.

**TrueNAS SCALE** 24.10 or newer runs plain compose files: *Apps → Discover Apps → ⋮ → Install
via YAML*, and paste [`packaging/truenas/compose.yml`](../packaging/truenas/compose.yml) after
replacing the pool name `tank`. Create the datasets first and give the `apps` user (568, the
file's `PUID`/`PGID`) write access to them, or set the ids to the owner of datasets you already
have. Older TrueNAS releases with the Kubernetes apps need a *Custom App* with the same image,
port, mounts and variables.

On both, open the interface by the NAS's IP address or its short name; a name under a router or
real domain needs to be added under *Settings → Security* first, see [Host names](#host-names).

## Monitoring with Prometheus and Grafana

The service exposes Prometheus metrics at `/api/v1/metrics`, behind a token that holds the
*Metrics* area alone. [`packaging/grafana/rdownloader-dashboard.json`](../packaging/grafana/rdownloader-dashboard.json)
is a dashboard for them: in Grafana, *Dashboards → New → Import*, upload the file and choose the
Prometheus data source that scrapes rDownloader. The scrape configuration:

```yaml
scrape_configs:
  - job_name: rdownloader
    metrics_path: /api/v1/metrics
    authorization:
      credentials: <a token with only the Metrics area>
    static_configs:
      - targets: ['rdownloader:8710']
```

The Compose service name works as it stands, unless you switched local names off under
*Settings → Security*, see [Host names](#host-names).

## Host names

rDownloader checks the `Host` of every request, as a defence against DNS rebinding. Behind a
port mapping the `Host` is whatever you type into the browser:

- **An IP address** (`http://192.168.1.20:8710`) and **`localhost`** always work.
- **Names only the local network knows** work as well: a single label such as `http://nas:8710` or
  the Compose service name another container uses (`http://rdownloader:8710` from Sonarr or
  Radarr), and names under `.local`, `.home.arpa` and `.internal`. A switch under
  *Settings → Security* turns that off.
- **The host of the external URL** works once it is set under *Settings → Security*.
- **Any other name** — `http://nas.lan:8710`, `http://downloads.example.org` — is refused with
  `403 request.host_not_allowed` until you add it to **Allowed host names** under
  *Settings → Security*. Open the interface by its IP address to do that.

**A switched-off administrator login does not apply inside a container.** It trusts only
requests from this machine's loopback address, and behind Docker's port mapping every request
arrives from the bridge gateway — so the login stays required. Use the password, or a machine
token for tools.

## Building the image yourself

```bash
scripts/build-plugins.sh          # first! see below
scripts/docker.sh build           # the `runtime` target, cargo capped at JOBS=4
scripts/docker.sh run --port 8710
```

The image's default target, `runtime`, compiles rDownloader inside the image and is meant for
`scripts/docker.sh` alone; a build from a binary you already have takes the `prebuilt` target
(below). Four things that bite, which the script takes care of:

- **Build the plugins first — for either target.** Both copy the bundled plugins from
  `dist/plugins`, which is gitignored and only `scripts/build-plugins.sh` fills. A fresh clone
  has an empty directory, and the image then ships **no bundled plugins at all** — no hoster
  resolvers, no intake parsers. `scripts/docker.sh` warns before it builds; the service logs
  `no bundled plugin packages found` at startup.
- **Cap the compile.** `cargo build` inside the image otherwise uses every core;
  `scripts/docker.sh` passes `--build-arg RD_BUILD_JOBS=4`.
- **Name the build.** The context carries no `.git`, so the image cannot work out its own
  commit and build time for *Settings → About rDownloader*. `scripts/docker.sh` passes
  `--build-arg RD_BUILD_COMMIT=… --build-arg RD_BUILD_TIME=…`, worked out by
  `rd_build_stamp` in `scripts/lib/version-file.sh`; without them both show as "unknown".
- **Docker Desktop on WSL.** It writes `credsStore: desktop.exe` into `~/.docker/config.json`,
  and with WSL interop disabled that helper cannot be executed — every pull fails with
  `exec format error`. `scripts/docker.sh` builds against a credential-free config to avoid it;
  for a `docker build` of your own, remove the `credsStore` line or set `DOCKER_CONFIG` to a
  directory containing only `{"auths":{}}`.

### Two targets: compiled here, or copied from a release build

`docker/Dockerfile` ends in two targets that share every runtime layer — tools, user, volumes,
entrypoint, health check:

| Target | Binary | Used by |
| --- | --- | --- |
| `runtime` (default) | compiled in the image's own Rust stage | `scripts/docker.sh build` only |
| `prebuilt` | copied from `dist/docker/linux-<arch>/rdownloader` in the build context | CI, the release workflow, a `docker build` of your own |

Both take the bundled plugins from `dist/plugins`: run `scripts/build-plugins.sh` before either.

The release does not compile rDownloader a second time for the image: its `container` job takes
the executable from the `rdownloader-linux-x86_64` and `rdownloader-linux-aarch64` archives the
`binaries` job of `release-binaries.yml` built (the latter on GitHub's native arm runner), usually
in the release candidate's run — the same bytes the shipped tarballs carry — unpacks them to `dist/docker/linux-amd64/` and
`dist/docker/linux-arm64/`, builds `--target prebuilt` for both platforms, smoke-tests the amd64
image (`scripts/docker-smoke.sh`) and only then pushes. `:latest` moves only for the newest
`vX.Y.Z` tag. CI builds the amd64 release binary on the runner and smoke-tests the same target;
arm64 is built only at a release.

**glibc floor.** A prebuilt binary runs only on a glibc at least as new as the one it was linked
against. The release binaries are built on `ubuntu-24.04` / `ubuntu-24.04-arm` (glibc 2.39); the
runtime base is `debian:trixie-slim` (glibc 2.41). Moving the release runners to a newer Ubuntu
means checking the base first. The `prebuilt` target runs `rdownloader --version` as its last
step, so a binary that is missing, for the wrong architecture or linked against a newer glibc
fails the image build rather than the first start.

To use the `prebuilt` target yourself, put a Linux binary built on a system with glibc 2.41 or
older where it expects one:

```bash
scripts/build-plugins.sh
mkdir -p dist/docker/linux-amd64
cp target/release/rdownloader dist/docker/linux-amd64/
docker build --file docker/Dockerfile --target prebuilt --tag rdownloader:local .
scripts/docker-smoke.sh rdownloader:local
```

For a multi-arch image, put the arm64 binary into `dist/docker/linux-arm64/` as well:

```bash
docker buildx build --file docker/Dockerfile --target prebuilt \
  --platform linux/amd64,linux/arm64 --tag rdownloader:local .
```

## Troubleshooting

| Symptom | Where to look |
| --- | --- |
| Container never becomes healthy | `docker logs rdownloader`; wait for `rDownloader listening` |
| Is the service alive? | `curl -fsS http://127.0.0.1:8710/api/v1/health` |
| Environment and paths sane? | `docker exec rdownloader rdownloader doctor` |
| No hoster resolvers | Startup log says `no bundled plugin packages found` — rebuild with plugins |
| Downloads fail with permission errors | `PUID`/`PGID` do not match the folder owner on the host |
| Container exits with `PUID=… is not a numeric id` or `would run the service as root` | Set `PUID`/`PGID` to the numbers `id -u`/`id -g` print; root only with `RDOWNLOADER_ALLOW_ROOT=1` |
| A storage root is badged NOT PERSISTENT | The path is not mounted — add a volume for it |
| Media downloads fail | *Settings → Tools*; try a newer yt-dlp in `/config/vendor` |
| Automations or subscriptions run at the wrong time | `TZ` is unset, so the container runs on UTC |
| Bandwidth windows or quiet hours apply at the wrong time | The time zone under *Settings → Bandwidth*, see [Time zone](#time-zone) |
| Finished files are gone after an image update | `/downloads` or a storage root was not mounted, see [Volumes and paths](#volumes-and-paths) |
| The log level in the interface is locked | `RUST_LOG` is set in the container's environment — remove it to choose the level there |
