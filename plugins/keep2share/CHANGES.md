# Changes

## 0.7.31

Maintenance release: internal changes only, no change in behaviour.

## 0.7.30

Errors are read by a new table: a used-up daily allowance is tried again every two hours, and a file that cannot be handed out right now is tried again instead of asking for premium. Without an account, every stated limit holds back the other free links for exactly the time the service names.

## 0.7.29

Signs in once and reuses the session for all files of the account, instead of signing in for every file. When the hoster ends the session, the plugin signs in again once.

## 0.7.28

A link is shown as offline only when the hoster says that the file is gone. An error, a login page or an answer that leaves the file out shows it as unknown, and the other links of the check keep their result.

## 0.7.27

Maintenance release: internal changes only, no change in behaviour.

## 0.7.26

Links are read without a general address parser now, which makes the plugin smaller. A link with a user name, a backslash or a parent-folder step in its path is no longer taken for one of this hoster's links.

## 0.7.25

Maintenance release: internal changes only, no change in behaviour.

## 0.7.24

Maintenance release: internal changes only, no change in behaviour.

## 0.7.23

Maintenance release: internal changes only, no change in behaviour.

## 0.7.22

The package names its license, the GNU General Public License version 3 or later. French texts use French typography.

## 0.7.21

Maintenance release: internal changes only, no change in behaviour.

## 0.7.20

Maintenance release: internal changes only, no change in behaviour.

## 0.7.19

Maintenance release: internal changes only, no change in behaviour.

## 0.7.18

Maintenance release: internal changes only, no change in behaviour.

## 0.7.17

Maintenance release: internal changes only, no change in behaviour.

## 0.7.16

Maintenance release: internal changes only, no change in behaviour.

## 0.7.15

Maintenance release: internal changes only, no change in behaviour.

## 0.7.14

The plugin's description now appears in German, Spanish and French as well.

## 0.7.13

When the service answers with a rate limit or a server error and states no wait, the plugin now
pauses for one minute or five minutes before the next try instead of retrying at once.
