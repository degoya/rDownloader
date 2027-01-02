# Release notes

What each rDownloader version changes for you, in a few plain points. The update dialog, the
Updates page and the GitHub release show them; every detail, for developers too, is in
[CHANGELOG.md](CHANGELOG.md).

<!--
How a section is written (scripts/release-notes.sh --check holds the rules): "## X.Y.Z", newest
first, then one to eight "- " points in English of what a user notices: what is new, what works
better, what is fixed. At most 200 characters each, ending with a full stop. No job numbers, no
paths, no code, no internals (release pipeline, tests, refactoring). A version without anything a
user notices says only: Maintenance release: internal changes only, no change in behaviour.
-->

## 1.80.0

<!-- draft: the notes of the version in the making -->

## 1.79.0

- The next download now starts while the finished file is still being checked. This helps most with large files on slow disks.
- AllDebrid and Real-Debrid can now tell before the download whether a file is still there.
- The Updates page now lists your updates so far: date, old and new version, how it ended and why one did not work.
- For containers: after an update that worked, the update helper removes the old image it no longer needs. You can switch that off.
- If a plugin is switched off, its links now say so and name the plugin. Before, they said that no plugin was installed.
- An older version that finds the database of a newer one now says what happened and which backup copy leads back.

## 1.78.0

- New, and ON BY DEFAULT: Sonarr and Radarr can remove a finished torrent they added, with its files, once it no longer seeds.
- To switch that off: Settings, Clients & API, API & MCP, "Clear finished torrents", then turn off "Allow removal with files". Finished files then always stay.
- If a torrent does not seed, Sonarr and Radarr now move its file into your library instead of copying it. That saves time and space.
- Never removed this way: torrents you added yourself or had before this version, files you put there yourself, and unpacked files.
- When the disk is full, the log of Sonarr and Radarr now says so; before, it called the torrent broken. A folder that cannot be written shows as an error there, not as missing connections.
- A restart no longer loses the last part of a running torrent.
- The search now says when an indexer refuses your key, instead of calling the indexer unreachable.

## 1.77.0

- New cards below the download list show how many packages wait, run or are done, and the overall progress. What needs attention stands out, and a click shows it.
- A package no longer counts repair files it does not need, so a finished film no longer looks like one of eleven files.
- A Usenet download with missing parts that cannot be repaired now ends as failed. Before, it could look finished, and Sonarr or Radarr imported a damaged video.
- Sonarr and Radarr now learn why a download failed, that the queue is paused and that a torrent finds nobody to load from. An unfinished torrent they remove takes its files with it.

## 1.76.0

- Every theme now comes in light and dark: Midnight, OLED, Sand and High contrast too. Choose the brightness freely or follow your system, also when the theme comes from the server.
- The backup history has a button to clean it up: only the latest successful backup stays in the list. No backup file is deleted.
- In Docker, rDownloader can now be updated with a button. A small helper you set up on your server does the work; rDownloader itself gets no access to Docker.
- Bundled libraries and fonts are up to date, on Linux also the library that connects to the desktop.

## 1.75.0

- Many new themes: Midnight, OLED black, Sand, High contrast, and eleven colour families such as Nord, Dracula and Solarized, each light and dark.
- Theme and accent colour can now be set for every device at once, sign-in page included, and a backup keeps them. A browser can still have its own.
- The statistics now show the average and highest speed per hoster, and whether the hoster or your own connection is probably the limit.
- Replaced plugin versions are removed by themselves once the new one has worked. A switch on the plugins page keeps them.
- You can stay signed in on your own devices: tick the box when you sign in. The session list shows them and ends them.
- Creating an API token, pairing a device and switching off the sign-in now ask for your password. Existing tokens and devices keep working.
- After a full restore you now sign in again on every device.

## 1.74.0

- A Rapidgator file no longer stops when your connection or VPN was down for a while. Only real refusals count, and files 1.73 stopped at a missing answer go on by themselves.
- When a link check gets no answer, it is tried two more times before the link is shown as unknown.
- In Firefox, sending a website's login or solving a captcha now goes on after you allow the website. Before, it stopped when Firefox closed the small window.
- When links from Click'n'Load are set to start by themselves, the browser's notice now says so, instead of telling you to start them.
- The average in the speed graph now counts only the time in which something was downloading.

## 1.73.0

- Rapidgator and Keep2Share now sign in once and reuse it for all files, so many files no longer run into the login limit. If a hoster does limit sign-ins, all files of that account wait together.
- rDownloader names its sources: it learned from the open source programs JDownloader and pyLoad, and one list still follows JDownloader closely. The notices under Settings, About list them all.
- New: links that a website sends by Click'n'Load can start by themselves once they are found online. Off until you switch it on. In Firefox, allowing a website now works at the first click.
- Finished packages can leave the list at once instead of after an hour or more. Your files stay on disk.
- The download list now shows which packages are at work, which wait and in what place, and why one is held. Active packages can be shown first.
- The speed graph shows the average and your limit. Speed limits no longer let a little extra through, and torrents now keep the limit you set by hand.
- Log entries can be copied or saved as a text file without passwords, links and addresses. Equal messages are shown as one row. Diagnostic bundles now also remove IPv6 addresses.
- Rapidgator downloads stop after three refused tries, as the site asks, until you start them again. 39 file sites we could not confirm are no longer supported; their links say so.

## 1.72.0

- A full backup now brings back your plugins, which ones are switched off, and all saved sign-ins. Restore it on a new installation and everything is as before.
- The setup assistant has a second way: restore from a backup. Choose the file, enter its passphrase, and sign in with your old password.
- Plugins from a backup pass the same check as an installation. One that fails is left out, and you are told why.
- The second factor of your sign-in is never in a backup. After moving to another machine, a notice leads you to setting up a new one.
- Older versions cannot open a backup made with this version. Your older backups still work here.
- Importing settings no longer makes two hotfolders watch the same folder.

## 1.71.0

- A download that became much slower now says why, if this can be measured: the hoster sends slowly, or the drive writes slowly.
- When a connection becomes very slow, a new one takes over once. We saw such a drop only on a test server, not at a real hoster. You can switch this off.
- The diagnostic bundle now shows the speed of the last two hours, without file names, links or addresses.
- A hotfolder can start links from containers such as .dlc by itself once the check has found them online. The switch is off at first.
- The form for a new hotfolder suggests a folder that works, also in Docker. If a folder is refused, the message names one that works.

## 1.70.0

- Torrents now start on systems where IPv6 is switched off completely; they use IPv4 there.
- On such systems the desktop agent no longer says that another program is using its port.

## 1.69.0

- Downloads with an account that allows only a few connections now use them until the last file is done. Before, large files at the end of a list often ran on one or two.
- A connection that becomes free goes to a waiting file first, then to the file that has the fewest.
- When a hoster refuses a connection, the download keeps its link instead of asking for a new one, and rDownloader asks far less often.
- One file whose server is broken no longer slows down the other downloads of the same account.
- Pausing a download now also holds when it was just about to try again by itself.

## 1.68.0

- TorBox: if your account's queue is full, the job now waits, shows the reason and tries again by itself, for up to a day.
- Start at login: switching it off in one copy no longer removes another copy's entry, and the tray says when it is set for another folder. Uninstalling leaves the entries of other programs alone.
- The desktop agent connects by itself once a locked keyring or keychain is opened, and keeps running after an interrupted update.
- Updating or restarting the server from the tray: a double click no longer counts as the answer when downloads are running.
- Click'n'Load works with more sites that send encrypted links, and the browser extension combines its notifications.
- Videos: the chosen quality now also counts without ffmpeg, and "Audio (MP3)" loads only the sound where the page offers it.
- Livestreams of channels with { or } in their name can be recorded. A batch-file in your own yt-dlp configuration is no longer used.
- Your own site rules can send a form to the page they just read, and forms keep their fields when a site passes them on.

## 1.67.0

- Video pages, galleries and livestreams: a link that may not reach your own network is now checked at every connection, also after a redirect. Until now only its first address was.
- If a video or gallery program has a proxy in its own configuration file, that proxy is still used first. Set the proxy in rDownloader instead.
- TorBox: a job that failed or expired there now ends with a message instead of waiting forever.
- TorBox: if your account already holds the same content in a job that has not ended, rDownloader follows that job instead of reporting an error.
- A download no longer fails now and then because another file of the same package finished at that moment.
- If a drive is missing after an interrupted torrent move, rDownloader now waits for it and cleans up afterwards. The torrent keeps seeding where its files are complete.
- A video or gallery with a $ in its title keeps its name and is found by post-processing. Some galleries loaded through a proxy get an underscore instead.
- Your own site rules now have limits for size and time. A rule that goes past them ends with a message instead of running on.

## 1.66.0

- Moving a package into a folder inside its old one now works, also with links and drives that are mounted twice. A link that another package needs stays where it is.
- A move to another drive that was interrupted no longer leaves a second copy of unpacked files.
- A torrent can no longer be checked while its files are being moved, or moved while it is being checked. A message says so, and you can try again shortly.
- TorBox: when all your slots are taken, a job now waits and carries on by itself instead of failing.
- Saving a backup passphrase or another secret in your browser no longer replaces your saved sign-in password. The browser keeps it as a second entry.
- A subscription now says whether its entries may point into your own network. New subscriptions to public addresses may not, existing ones work as before.
- For users of the API: the event about a finished reconnect needs the administration permission. A script that adds subscriptions must allow entries in your own network if you need them.

## 1.65.0

- For users of the API: a token without queue access now sees download addresses shortened. Whoever changes a server's address must send its password or key again. Check your scripts.
- The full backup now holds your scripts and the archive password list. Version 1.64 and older cannot restore a backup made by 1.65; backups from older versions still work.
- Packages sharing a folder no longer lose each other's files, and files of the same name from two archives are both kept. Archives are deleted only once the unpacked files are safely on the disk.
- "Move" after an upload deletes only the package's own files. A second package of the same name gets its own folder at the destination, which must allow listing its folders for this.
- WebDAV uploads sign in and take files up to 60 MB; use rclone for larger ones. The login for them can now be created in the settings.
- If the unpack program is missing, a package is now shown as not unpacked instead of finished. Its archives stay, and you can unpack it later.
- Downloads over unstable lines keep what has arrived, and the retry count starts again after real progress. A Usenet server that refuses the login is paused instead of asked over and over.
- A plugin update that wants access to more waits for your click. Updates check the free space first and give large databases more time. Subscriptions no longer load cleared entries again.

## 1.64.0

- Browsers no longer fill your sign-in password into other fields, such as the archive password. Please check the archive passwords of your existing packages and remove your sign-in password there.
- For users of the API: a token that may only read now sees whether a package has an archive password, but not the password. Give the token queue access if it needs the password.
- Moving a package to the folder it is already in, reached by another path such as a linked folder, no longer deletes its files. Sorting no longer deletes a film or episode already in its place.
- If undoing a failed restore or update is itself interrupted, by a power cut or a full disk, your database and stored credentials are no longer lost.
- The cleanup after unpacking no longer removes files from torrents, which could damage a torrent you were still sharing.
- Links behind a multihoster that cannot check them are now checked at the file host, which sees your IP address. You can switch this off. Links nobody can check show as unknown, not as failed.
- Moving packages to another drive no longer blocks other downloads and goes on after an error. Deleting packages with many files and overwriting existing files are much faster.
- An archive password written into a name in double curly brackets is now taken out of the name and set as the archive password. Premium.to is confirmed with a real account.

## 1.63.0

- Premium.to is supported as a multihoster: enter your user ID and API key as an account. It is built from the published description and could not be tested with a real account.
- If a target drive disappears during a download, the download waits for it and continues when it is back. A file is no longer reported as finished with a part missing.
- Long lists: removing, pausing and seeding files, the end of a download and the online check in the LinkGrabber take less work, so the program stays responsive with thousands of links.
- SFTP: very large folders are read up to a limit and say so, and a server you confirmed that suddenly shows another kind of key is reported as changed. The SSH library is updated.
- Torrents: a changed tracker list takes effect at once and after a restart, and stopping a magnet link ends its search. A file you pause during a reconnect stays paused.
- LinkGrabber: a playlist cut to its first 200 entries says so, and links you moved by hand stay in their package when you regroup. Failed stream recordings name the reason.
- Usenet files that belong together stay together when a name is already taken, and uploads to Azure start again by themselves when the server dropped the parts already sent.
- Thanks to NeoCortex3, whose pull request showed how Premium.to redirects downloads and counts traffic.

## 1.62.0

- Interrupted downloads and live recordings resume more reliably: after a crash, a change of mirror or a package move, files no longer end up with missing data, and finished parts are kept.
- Torrents: "Share data with other peers" switched off, the default, now also stops uploads while downloading. Until now, data was still uploaded during a download.
- Torrents run again after a pause, a restart or changed settings. Trackers on your own network are left out by default; if you run one yourself, allow it under Settings > BitTorrent.
- Unpacking: packages waiting at a restart are no longer forgotten, and archives of the same name in different folders are all unpacked. The first start may unpack packages forgotten earlier.
- Two videos with the same title in one folder are both downloaded, and large files from MEGA keep their progress when interrupted.
- Security: stricter limits for repair files, Click'n'Load scripts and answers of trackers and servers, and logins in addresses are hidden in more places. Updating is recommended.
- Existing files: FTP, SFTP, object storage, plugin and Usenet downloads now follow your rule too, instead of replacing or renaming on their own. A category's own rule is saved now; please check yours.
- The managed yt-dlp is 2026.12.12, which repairs downloads from Bilibili. Traffic budgets count correctly, and a settings import keeps the quota of Usenet servers.

## 1.61.0

- DLC and other link containers with more than 100 files are now imported whole; one container may hold up to 2,000 links.
- DDownload: when all of an account's connections are busy, the link already made is kept for the next try, so each file costs one link.
- The plugin engine and the 7z unpacker are on their newest versions; plugins stay held to their memory limit.

## 1.60.0

- Plugins: the plugin contract moves to version 0.12.0. Plugins built for 0.11.0 are refused and no longer load; every bundled plugin is updated, and third-party plugins have to be rebuilt.
- The account list shows how much traffic an account has used beside what is left, for DDownload and KatFile.
- DDownload: up to ten files run at once again; they share the account's connections, and a file alone still uses them all. At the limit, files wait instead of failing.
- The account check shows "unlimited traffic" for an account without a traffic cap, instead of a figure of several petabytes.
- A subscription's priority now applies to the packages it creates. Left on "Category default", they follow their category; a chosen priority stays when the category changes.

## 1.59.1

- After a hoster refused a download for a moment, the retry no longer asks the hoster for a second download link, which some hosters count as traffic.
- DDownload: a page the plugin does not recognize no longer leads to a second download link and no longer blocks the account; it is reported as unrecognized, with the page named.
- DDownload and KatFile with an API key: one request less per download attempt, and requests are spaced to the hoster's limit, so many files starting at once no longer fail.
- The log and the diagnostic bundle record a hoster account's remaining traffic at the start and end of each package, so what a package cost can be read off.

## 1.59.0

- Security fix: the engine that runs plugins is updated for three flaws through which a faulty or hostile plugin could crash the program or damage its memory.
- Privacy fix: diagnostic bundles could contain names of downloaded files, subscriptions and news servers, message IDs and indexer addresses; these are now left out, as the preview shows.
- On Windows, system libraries and programs are loaded only from the Windows system folder, so a file planted next to rDownloader cannot be run in their place.
- A priority you choose for a package now stays, even in a category with a different default; a package without a chosen priority still follows its category.
- Adding an NZB that is already in the download list now says so and leads to it, instead of an internal error.
- The diagnostic bundle offers its Create button together with the preview, so no button looks active and does nothing.

## 1.58.0

- FileJoker links that contain /file/ download again instead of being refused after the LinkGrabber.
- Hoster accounts can be taken over from another download manager's account file, with a preview first.
- Usenet servers and categories can be taken over from a SABnzbd or NZBGet configuration.
- The setup wizard offers these imports, and categories can now set a default priority for new downloads.
- Changing a package's category again while its files are still being moved no longer leaves them in the first folder.

## 1.57.0

Maintenance release: internal changes only, no change in behaviour.

## 1.56.0

- A server that stops answering no longer holds a download for good: HTTP downloads retry after two minutes of silence, and a silent Usenet server is given up after 30 seconds.
- Stored .gz archives now arrive exactly as the server holds them, and FTP, SFTP, bucket and plugin downloads resume after a power cut without empty or stale bytes in the file.
- Stopping a download or reaching a time limit now also ends the programs a tool started, such as ffmpeg behind yt-dlp or the children of your own scripts.
- When the master key file cannot be read or the port is taken, rDownloader stops with a clear message instead of making a new key that locks your saved passwords away.
- Plugin signatures are checked strictly, an API token can no longer raise its own limits, and every agent pairing, ended session and refused passkey sign-in is written to the audit log.
- While idle, rDownloader no longer runs a system check every few seconds unless you pause on battery or metered networks, and the web interface opens faster and asks nothing while hidden.
- A network drive that hangs no longer holds the whole queue, and pasting more than 10,000 links at once is refused with a clear message.
- Every plugin now shows its run history, and the e-mail and SFTP libraries are updated for newly reported security issues.

## 1.55.0

- The managed yt-dlp is updated to version 2026.12.06 and brings the video site fixes released since August.
- The libraries the app is built on are brought up to date.

## 1.54.0

- When a multihoster account hits its limit or cannot serve a hoster, the download moves on to your next account by itself instead of failing.
- You can now set the order of your accounts yourself, and give single hosters an order of their own in the account settings.
- The browser extension, the clipboard in the tray and intercepted downloads can now send links straight to the queue, skipping the LinkGrabber.
- AI assistants connected over MCP can now run short read-only programs that combine several queries into one answer.
- Deleting a finished torrent with its files now really removes them from disk.
- Deleting or moving a package now only touches its own files inside its own folder, never a file of another package.

## 1.53.0

- When you delete packages, you can now also delete their finished files from disk; the dialogs say plainly that otherwise the files stay in the folder.

## 1.53.0-beta.2

- When you delete packages, you can now also delete their finished files from disk; the dialogs say plainly that otherwise the files stay in the folder.

## 1.53.0-beta.1

Maintenance release: internal changes only, no change in behaviour.

## 1.52.0

- Signing in to an SFTP server with an RSA key works again on current OpenSSH servers, which refuse the outdated signature method.
- Two file hosts that no longer exist, file-upload.org and moflix-stream.click, are no longer recognised.

## 1.51.0

- 7z archives with a crafted header can no longer stall unpacking for a long time.

## 1.50.0

- A SOCKS5 proxy for torrent peers and your bandwidth profiles now really apply to torrents.
- The AllDebrid and Premiumize sign-ins and the two checksum plugins carry their names in German, Spanish and French.
- Oversized name patterns in link filters and category rules are refused when you save them, as package-name rules already were.
- On a system without CA certificates, torrents skip router port forwarding, and the port test says why.

## 1.49.0

- A torrent or NZB link from Prowlarr is fetched once from check to queue, so your indexer counts one grab instead of three.
- Field borders and placeholders are easier to see in light and dark, and screen readers now hear the labels of icons, rates and time left.
- NZB files with an ampersand in a message id, group or password, and yEnc files with spaces in their name, are read correctly.
- Sonarr and Radarr no longer import twice when SABnzbd and qBittorrent share a category; a paused NZB stays paused.
- A finished torrent keeps its files where they are for seeding: archives are unpacked but kept, and a one-file torrent's folder no longer carries the extension.
- A link check no longer hangs on a host that ignores the first request, and several checks run side by side.
- The browser extension hands over link containers that a plain http page builds, and rDownloader starts on a system without certificates.
- Updated components: the plugin engine, the SFTP library and the tray menu move to new major versions; nothing changes in how they behave.

## 1.48.0

- The Firefox extension saves the address of an rDownloader on another machine again, shares a site's login and hands over Click'n'Load; plain http in your own network works too.
- Text, buttons and focus marks are readable in light and dark, and screen readers hear errors and progress.
- Single-key shortcuts are off until you switch them on in each browser, under Settings, Interface.
- Notifications come in German, English, Spanish or French; choose the language under Settings, Notifications.
- The queue page needs far less data while downloads run, and the interface opens faster.
- Saving the settings no longer overwrites what was changed in another window meanwhile.
- Handing an NZB link over to a provider keeps the key of your indexer on this machine.
- Sizes, numbers and sorting follow the language of the interface, and many hints name the right page again.

## 1.47.0

- In Firefox, DLC and other link containers a site builds in the page now reach rDownloader from a site you allowed.
- Updated components: the time library and the cron scheduler move to new major versions, and the web interface is built with Node 26; nothing changes in how they behave.

## 1.46.0

- Allowing a site in the browser extension works in Chrome and Edge; before, the browser refused it without asking.
- DLC and other link containers a site builds in the page now reach rDownloader from a site you allowed, instead of opening the browser's download window.
- An NZB hit of an indexer subscription can be handed straight to a provider such as TorBox; a setting hides the button.
- Check all in the indexer subscriptions box leaves switched-off subscriptions out.
- Updated components, and maintenance releases of the plugins built with them; nothing changes in how they behave.

## 1.45.0

- Updated components, among them the watched-folder monitor and the FTP and FTPS client; nothing changes in how they behave.

## 1.44.0

- A LinkGrabber package can be handed to a remote provider such as a debrid service in one step; a setting decides whether the handed-over links then leave the LinkGrabber.
- The browser extension can take over only the file types you list, or every type except those, for example only DLC containers.
- Two dead video hosts are no longer offered.
- Updated components, among them the 7z unpacker and the global shortcuts of the capture agent.

## 1.43.0

- The category list and the header of the System settings now fit a phone-width window instead of cutting off buttons and badges.
- Release subscriptions recognise IBM Z, POWER and RISC-V builds, so a subscription for 64-bit Intel or AMD no longer downloads them as well.
- "Queue finished" notifications and automations now also fire after a very quick download, and the remaining budget counts the package that just finished.
- gallery-dl's version is read correctly again, so the doctor and the settings agree and its minimum version is enforced.
- On Linux the capture agent keeps its settings in a folder named after it; settings in the old generic folder are not moved.
- An API request with the wrong method now answers "method not allowed" instead of a permission error.
- Sonarr and Radarr work with rDownloader as their Usenet and torrent client: NZB grabs, magnet links and the import of finished torrents no longer fail.
- Updated components, among them a fix for a reported issue in the MCP server's request handling.

## 1.42.0

- Stopping the service shuts every part down in order, a second Ctrl-C ends it at once, and the last lines of a stop reach the log.
- Torrent changes made at the same time, such as a move, a tracker scrape and seeding limits, no longer overwrite each other; tracker scrapes are faster.
- Database writes stay consistent when something fails part way, a resumed download keeps its cancel or block, and the health check reports a database that cannot be written.
- Reissuing two-factor recovery codes asks for your password again, and pairing the capture agent grants no more than the signed-in credential holds.
- Plugins may only use the secrets they declare and make a bounded number of requests per run; proxied requests, FTP transfers and thumbnails keep to the address rules.
- A captcha solver must use https unless you allow plain http, archive passwords no longer show in the process list, and unpacking can refuse a tool whose version is unknown.
- Hot folders skip symbolic links, archive member names that Windows cannot store safely are refused, and some NZB files that failed to import now import.
- The container and the Linux service units run with tighter default permissions, and local network names can be required to be listed before the web interface answers them.

## 1.41.0

- A new setting, "Package by package", finishes one package before the next begins; it is off by default and found beside the simultaneous downloads.
- On Windows, starting the service from the capture agent's command line now returns at once instead of waiting for as long as the service runs.

## 1.40.1

- On Windows the capture agent starts at login as itself, opens no window and runs no PowerShell or script helpers, so Microsoft Defender has less reason to quarantine it.
- The wiki explains what to do if Microsoft Defender quarantines rDownloader anyway: how to check the file, restore it and report the false positive.

## 1.40.0

- A failed package can be reset completely: every file it wrote is deleted and it starts again from the beginning, keeping the name, folder and password you chose.
- "Remove failed packages + files" now deletes all files of those packages from disk, finished parts included; a setting keeps the finished ones.
- The connection dot in the sidebar and the status dots in the settings sit centred on their glow again.
- PAR2 repair leaves damaged recovery data out instead of using it.

## 1.39.1

- Facebook videos fetched with your cookies are named after the post again instead of "Facebook".

## 1.39.0

- The capture agent has its own Windows installer, for a PC whose server runs elsewhere; it can start the agent at login.
- A capture agent that is not linked yet starts anyway and opens a page where you enter the server address and token, no command line needed.
- The capture agent's tray menu has a "Start at login" switch.
- After pairing, the settings show the server address to copy and where to paste it in the agent; the website offers the capture agent on its own.
- The start and stop scripts in the capture agent's own archives work again.
- An open indexer group in the review drawer now shows newly found hits once its last rows are decided, instead of staying empty.

## 1.38.0

- An MCP client connecting without a token now fails with a plain "not found" answer instead of a confusing "Unexpected token" error.

## 1.37.0

- Open packages, NZB imports and indexer groups are highlighted, so their buttons are no longer mistaken for the next group's.
- Links to uploadhub work at its new address.
- Security updates for two bundled libraries: the async runtime and a cryptographic number library.

## 1.36.0

- Facebook videos fetched with your cookies are named after the post again instead of "Video".
- Videos with a long title, such as a Facebook post, download on Windows again, and a video queued on its own is put in a package named after its site.
- After "Queue all" or "Dismiss all" in the indexer review, an open list shows the hits that arrived meanwhile at once.
- A security update for a bundled library that compares cryptographic values in constant time.

## 1.35.0

- In the indexer review, only an open list holds still: new hits wait behind a small "+N new" in its header, also while you page through it. Folded lists and new searches update at once.
- In Firefox, browser downloads such as invoices no longer fail when the extension cannot take them over, and the extension takes them over more reliably after the browser was idle.
- The browser extension's toolbar menu now has a switch for taking over browser downloads, so you no longer need its settings for that.
- Approving a download that sends data from your browser works again after you change which addresses it may use.
- Security updates for the bundled libraries that read ZIP archives, check server certificates and run plugins.

## 1.34.0

- A download that fails for a short while, such as a busy hoster server, is now retried after one, two and four minutes before it waits half an hour. Both waits can be set under Settings → General.

## 1.33.0

- Behind a proxy, rDownloader now checks the address a link leads to itself and has the proxy connect to exactly that address. A new switch per proxy profile lets the proxy resolve names instead.
- Webhooks, the IP check before a reconnect, object storage and site rules now keep that checked address through a proxy too, including the proxy set in the environment.
- When only the proxy could look up a site's name, downloads and push notifications now say so clearly instead of failing with a general network error.

## 1.32.0

- Videos, galleries and streams that need a sign-in now use the site's cookies from your authentication profile when links are checked, not only when they download.
- A Facebook video that is only shown to signed-in users now waits with a hint to hand over your session, instead of retrying every two minutes.
- Link checks use the authentication profile you chose for a link, and checks of WebDAV folders now send your user name and password or token.
- Torrent files from a web address and mirrors on another server are fetched with the matching sign-in and through your proxy.
- Links handed over from the browser extension are fetched through your proxy and trust your own certificate authority.
- Stream recordings now need streamlink 8.2.0 or newer; the tools page marks an older version as too old.

## 1.31.0

- LinkFilter rules can now catch links nothing can download, such as project pages from copied text, and hide or delete them; applying a deleting rule asks first.

## 1.30.0

- Security fix: the plugin runtime is updated to close twelve reported weaknesses.

## 1.29.1

- Downloads started and links added can now use your own notification text, with placeholders for how many arrived and their names.
- The traffic budget now counts from the first moment a bandwidth profile is active, so it runs out and notifies you as it should.
- Old plugin versions that can no longer load are cleaned up at start instead of filling the log with warnings every time.
- The diagnostic bundle now shows your notification rules, recent deliveries and package states, without names, texts or addresses.
- Security fix: the TLS library is updated to close four reported weaknesses.

## 1.29.0

- An automation that sets a category now moves the package's files into that category's folder, once any unpacking has finished.
- Changing a package's category in the downloads list while it is being unpacked now waits for the unpack instead of moving its archives away.
- An automation started by a finished download now runs once per file, not a second time after unpacking.
- Notification texts can show the traffic budget: new placeholders for the used, remaining and total volume and its period.
- New events for a paused, resumed or finished queue: get a notification or start an automation when the queue pauses or runs empty.
- In the notification template editor a clicked placeholder is inserted at the cursor and replaces selected text.

## 1.28.1

- Maintenance release: internal changes only, no change in behaviour.

## 1.28.0

- An automation's version history can be reset: every earlier version and its runs are removed and the current one becomes version 1, after a confirmation that says how much goes.
- Notification rules can set their own title and text with placeholders such as the package name, file, size, time and date, with a list of the placeholders and a preview in the rule editor.
- Lists without entries in the settings and elsewhere now show a clear empty state with a short explanation instead of a grey line.
- Plugin update notes that only say "maintenance" are left out; the update dialog shows the last change you would notice instead.

## 1.27.0

- Usenet downloads show how many connections are in use, per package, file and server, and no longer stall under a speed limit beside other downloads; cancelling them takes effect at once.
- Storage notifications name the storage location that ran out of space, and automations can be limited to one storage location.
- Package automations run once per finished or failed package; storage automations run when space runs low and can be set to run when it is free again.
- Downloads paused for low disk space resume once there is room for them instead of pausing over and over, and Usenet, torrent and media downloads now resume by themselves too.
- Each hand-over from the browser shows one notice, the extension popup says whether sending worked, and the desktop agent's notice speaks your language.
- The desktop agent on macOS uses your language even when it starts at login.
- In Firefox the extension declares the data it sends to rDownloader and asks for your consent before it hands over a site's cookies.
- Fixed: a media site that refuses downloads without its cookies, such as Bilibili, is no longer retried endlessly; the download says to hand over the site's cookies.

## 1.26.0

- Click'n'Load buttons on hoster pages now work through the browser extension, even without the desktop agent, for example when rDownloader runs on a NAS.
- Link containers such as DLC, CCF and RSDF reach rDownloader by double-click, a desktop drop shortcut, Send to, the browser extension or a drop on the web interface.
- Plugins now install from the plugin repository first, with the bundled ones as fallback, and an update fetches the plugins the new version needs beforehand.
- Notifications arrive once per moment: no repeated "Package finished", no repeating captcha or power reminders, and quiet hours end with one summary.
- A selection counts packages and files apart, for example "4 packages · 11 files selected".
- The Downloads and LinkGrabber toolbars are icon buttons whose tooltips name the action and its key.
- A category can be hidden from the selection lists while rules, subscriptions and filters still use it.
- The log level can be set in the settings, with debug logging for a limited time; the tray menu shows the version and opens the About page.

## 1.25.1

- Fixed: after updating the application, plugins built for the previous version are replaced by their new versions instead of staying unusable.
- Fixed: a new site-rule group named with capitals or spaces is saved instead of refused.
- The About page now links to the Licenses tab, where the projects rDownloader is built on are listed.

## 1.25.0

- The queue downloads in its order again: a file that fails briefly keeps its place, and one that keeps failing waits longer instead of holding up the rest.
- Pausing or resuming hundreds of files now happens at once instead of file by file.
- Re-resolve can check links right away and fill in their size before the download starts; links without an account are skipped and counted.
- Plex, Jellyfin and Emby can scan only the finished package's folder, with a path mapping from rDownloader's folders to the media server's.
- A pasted playlist becomes a package named after it, and LinkGrabber messages show their details in your language.
- The indexer review drawer no longer moves while you read it: new hits wait behind a button, and "all" acts only on what you see.
- The version now sits at the bottom of the sidebar, leaving the status bar room for your selection and its size.
- Fixed: the interface behind a reverse proxy under a sub-path, a torrent port another program already holds, and the bandwidth profile shown with none active.

## 1.24.0

- LinkFilter rules decide what arriving links do: hide them, keep them, or put them into a package or category. Hidden links stay in the LinkGrabber.
- Automations can run at set times, set a priority, pause or start the queue, unpack, notify you and add links; automations on a new subscription item now run.
- Pick a colour theme next to light and dark. Lists get right-click menus, columns to hide, packages in the search and a history export; downloads can start later or only at night.
- Plex, Jellyfin and Emby refresh their library when a package finishes, the installed app can show push notifications, and new events tell you when downloads start.
- Media links can keep only the audio as MP3, M4A, Opus or FLAC, download part of a video and pause between requests; 1080p presets and YouTube playlists now work.
- Video, gallery and stream downloads, video checks and recording thumbnails now go through the proxy you chose. AriaNg can connect, and torrents get limits and a port test.
- rDownloader and its agent update by themselves, restart when a plugin needs it and clear old backups. The tray shows the server, adds LinkGrabber links, pauses for games; every entry takes a shortcut.
- More bundled site rules, grouped by project, switched off and described in your language. The F key opens the indexer search from any page, and notices say only what happened.

## 1.23.0

- On macOS, a service that the keychain stops after an upgrade now always says so in its log and tells you how to allow it, instead of an unclear password error.
- The LinkGrabber shows more of its list: the indexer search opens in a drawer with the F key, the selection count sits at the list, and the selection bar fits one line in both lists.
- Site rules need no signature any more: export them with their switches and import them elsewhere after a preview. The app brings examples for free sites, and one button deletes all rules.

## 1.22.0

- An exported package now carries the NZBs of Usenet downloads and indexer results, so it imports anywhere without the indexer or its key; the import dialog also takes JDownloader crawljob files.
- The download list is more compact: the selection bar shows start, stop and remove as icons, a direct download opens in a dialog with the A key, and results appear as short notices.

## 1.21.0

- Packages can be exported as a link file, encrypted if you like, and imported again with the plugins installed now; a download can also be re-resolved with the current plugin.
- Set a stop mark on a download or a package and the queue pauses once it is done, as in JDownloader; downloads already running finish.
- A desktop agent installed without rDownloader on the same computer updates itself: it offers new versions in its tray menu and goes back if the new one does not start.

## 1.20.0

- Links from a series or release page on a short hoster address, such as ddl.to, now use your DDownload account instead of stopping as needing one.
- The labels beside a package name in the download list are now small icons with a tooltip, so the name and the file count stay readable.
- The remote jobs list filters by provider and state and clears in one go, either only here or also in your accounts at the provider.
- On macOS the service no longer hangs silently after an update when the keychain wants your approval; it stops and its log tells you how to allow it.
- The desktop agent no longer picks up passwords a password manager copies, and sends nothing to another program listening where rDownloader should be.
- The audit log shows whether an action came through the web, an AI assistant over MCP, the browser extension or a download client, and an API token can be limited to a number of calls per minute.
- Every site rule now shows where it came from, and an older signed rule file can no longer replace a newer one.
- A changed proxy or server address asks for its password again instead of sending it to the new host, and bucket storage never follows a redirect.

## 1.19.0

- When a premium account's daily traffic is used up, its downloads wait instead of being blocked, the account or the queue pauses as you set it, and it continues by itself.
- A package with missing files is no longer shown as finished or unpacked with gaps.
- Failed and blocked downloads reset in one click, and the download list sorts by any column without changing the queue order.
- A series page from the clipboard, the browser extension or Click'n'Load opens the release choice; warez.cx pages offer it too, and the captcha window always shows in front.
- A resumed download no longer continues a file that changed on the server, and notifications or auto-queued releases are no longer lost under load.
- Links from Click'n'Load, the clipboard, the extension, AI tools or a site's release page can no longer make rDownloader reach your own machine or local network.
- Restoring a backup or importing settings asks for your password again, a changed or damaged backup is refused, a restore no longer fills the disk, and a bucket key never goes to a new server.
- AI assistants over MCP can't set scripts unless you allow it, ask before emptying lists, and never see webhook keys.

## 1.18.0

- Packages in the Downloads and the LinkGrabber stay open or closed across reloads, open or close all at once, and start closed or open as you set it.
- A site rule can now split a page with several releases into one package per release, with the same file at different hosters shown as mirrors.
- hide.cx, warez.cx and serienjunkies.org pages are now recognised by the rules that come with rDownloader.
- A series page such as serienjunkies.org now lists its releases by season in the LinkGrabber first: pick the seasons, episodes and qualities you want, and only those are fetched, one captcha each.
- The capture agent can pause clipboard watching from its tray, a shortcut or the settings, so copied links stay out of rDownloader until you switch it back on.
- Every tray command of the capture agent has a system-wide keyboard shortcut you set yourself, and a new command hands the clipboard over once, even while watching is paused.
- Long pick lists of your own categories, accounts, proxies, profiles and the like now have a search field: type part of a name and press Enter.

## 1.16.1

- Click'n'Load from hide.cx now reaches the LinkGrabber.

## 1.16.0

- The settings pages for notifications, backup and restore, About, remote transfers and media are now split into tabs, like the other long settings pages.
- The search in the settings opens the right tab on these pages, and a half-filled form survives a switch between tabs.

## 1.15.0

- When a new version is available, the Updates page now says so at the top, with its highlights and a button to install it.
- What's new in an update is now described in plain words, with links to the full changes and to the release page.
- Long release names in a subscription's entries no longer push its actions off the screen.
- Any subscription entry can be queued again, including one you discarded by mistake.
- Indexer subscriptions no longer miss entries when many new ones arrive between two checks.
