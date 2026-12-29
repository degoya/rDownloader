# Changes

## 0.10.42

Maintenance release: internal changes only, no change in behaviour.

## 0.10.41

When an account's connections are all in use, the link DDownload made is kept for the next attempt instead of being asked for again, so a file costs one link.

## 0.10.40

The account check also reports how much traffic the account has used, and the account list shows it beside the traffic left.

## 0.10.39

Several files of one account share its connections, so ten files run at once without failing, and a file alone still uses all of them; a refused download now says at which step DDownload refused it (file page, form or link).

## 0.10.38

An API key no longer asks for the undocumented direct-link endpoint, which saves a request on every download attempt; API requests with one key are spaced to three a second, so many files starting together no longer fail.

## 0.10.37

An account no longer asks DDownload for a second download link after a page it does not recognize; such a page is reported as unrecognized instead of as an invalid account, and more wordings of a used-up traffic quota are read as one.

## 0.10.36

Links whose path starts with /file/ before the file code are recognised too, and fetched exactly as given.

## 0.10.35

Links are read without a general address parser now, which makes the plugin smaller. A link with a user name, a backslash or a parent-folder step in its path is no longer taken for one of this hoster's links.

## 0.10.34

A countdown or wait notice that sits next to accented or other non-Latin text on the hoster's page no longer stops the download with an internal error. An absurd stated wait or account expiry date is capped or ignored instead.

## 0.10.33

Maintenance release: internal changes only, no change in behaviour.

## 0.10.32

Maintenance release: internal changes only, no change in behaviour.

## 0.10.31

Maintenance release: internal changes only, no change in behaviour.

## 0.10.30

The package names its license, the GNU General Public License version 3 or later. French texts use French typography.

## 0.10.29

Maintenance release: internal changes only, no change in behaviour.

## 0.10.28

Maintenance release: internal changes only, no change in behaviour.

## 0.10.27

Maintenance release: internal changes only, no change in behaviour.

## 0.10.26

Maintenance release: internal changes only, no change in behaviour.

## 0.10.25

Maintenance release: internal changes only, no change in behaviour.

## 0.10.24

Maintenance release: internal changes only, no change in behaviour.

## 0.10.23

Maintenance release: internal changes only, no change in behaviour.

## 0.10.22

Maintenance release: internal changes only, no change in behaviour.

## 0.10.21

A premium account whose daily traffic is used up is no longer reported as invalid: its downloads
wait and continue once DDownload allows traffic again, instead of being blocked.

## 0.10.20

A page the site sends without a content type is now recognised as a page, so it is no longer saved
as the downloaded file.
