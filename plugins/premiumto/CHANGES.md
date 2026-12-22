# Changes

## 0.1.0

First release: resolves other hosters' links through a premium.to account. The account check
reports the remaining traffic from `traffic.php`, the multihoster catalogue comes from
`hosts.php`, and downloads run through premium.to's `getfile.php` endpoint with the account's
user id and API key attached by the transfer engine as query parameters.
