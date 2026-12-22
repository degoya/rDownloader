use super::map_stream_error;
use rd_core::FailureKind;

#[test]
fn errors_map_to_retry_policy() {
    assert!(matches!(
        map_stream_error("error: No plugin can handle URL: https://x").category,
        FailureKind::Unsupported
    ));
    let offline = map_stream_error("error: No playable streams found on this URL");
    assert!(matches!(
        offline.category,
        FailureKind::Transient {
            retry_after_seconds: Some(300)
        }
    ));
    assert!(matches!(
        map_stream_error("some transport error").category,
        FailureKind::Transient { .. }
    ));
}

/// RD-1240-29: streamlink's words for a proxy that refused the profile's password are the
/// proxy's permanent failure, not a recording retried every two minutes.
#[test]
fn a_proxy_refusing_its_password_is_a_proxy_failure() {
    let failure = map_stream_error(
        "[cli][info] Found matching plugin twitch for URL https://www.twitch.tv/example\n\
         error: Unable to open URL: https://gql.twitch.tv/gql (HTTPSConnectionPool(host=\
         'gql.twitch.tv', port=443): Max retries exceeded with url: /gql (Caused by \
         ProxyError('Unable to connect to proxy', OSError('Tunnel connection failed: 407 \
         Proxy Authentication Required'))))",
    );
    assert_eq!(failure.code.as_deref(), Some("proxy.auth_failed"));
    assert_eq!(failure.category, FailureKind::Permanent);
}
