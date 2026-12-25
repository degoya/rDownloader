use std::time::{Duration, Instant};

use aes::Aes128;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::{
    Encryptor,
    cipher::{
        BlockModeEncrypt, KeyIvInit,
        block_padding::{NoPadding, Pkcs7},
    },
};

use crate::jk::{Budget, MAX_JS_TICKS, decode_key, evaluate_jk, extract_static_key};
use crate::{MAX_CRYPTED_BYTES, RefusalKind, decrypt, decrypt_with};

/// The key `source` evaluates to, in this process and without a clock to lose against; the
/// process of its own and its deadline have their tests in `evaluator_tests`.
fn evaluated(source: &str) -> anyhow::Result<[u8; 16]> {
    decode_key(&evaluate_jk(source, without_deadline(MAX_JS_TICKS))?)
}

const KEY_HEX: &str = "abababababababababababababababab";

/// What a hoster page posts as `crypted`: the links, encrypted with the key as its own IV.
fn crypted(plaintext: &str) -> String {
    let key: &[u8; 16] = &[0xab; 16];
    let mut buffer = vec![0_u8; plaintext.len() + 16];
    buffer[..plaintext.len()].copy_from_slice(plaintext.as_bytes());
    let encrypted = Encryptor::<Aes128>::new(key.into(), key.into())
        .encrypt_padded::<Pkcs7>(&mut buffer, plaintext.len())
        .expect("encrypt")
        .to_vec();
    STANDARD.encode(encrypted)
}

/// [`crypted`] as a sender writes it that fills the last block with zero bytes, or adds nothing
/// when the text ends with a block; `text` brings those bytes itself.
fn crypted_as_is(text: &[u8]) -> String {
    let key: &[u8; 16] = &[0xab; 16];
    let mut buffer = text.to_vec();
    let encrypted = Encryptor::<Aes128>::new(key.into(), key.into())
        .encrypt_padded::<NoPadding>(&mut buffer, text.len())
        .expect("whole blocks")
        .to_vec();
    STANDARD.encode(encrypted)
}

#[test]
fn accepts_literal_or_javascript_wrapped_static_keys() {
    let expected = [0xab_u8; 16];
    assert_eq!(
        extract_static_key("function f(){ return 'abababababababababababababababab'; }")
            .expect("one unambiguous literal"),
        Some(expected)
    );
    // The `key` form: the field is the key itself.
    assert_eq!(
        extract_static_key("  abababababababababababababababab  ").expect("a bare key"),
        Some(expected)
    );
}

#[test]
fn evaluates_non_literal_key_in_the_sandbox_without_host_apis() {
    let script =
        "function getKey(){ return ['abababab','abababab','abababab','abababab'].join(''); }";
    assert_eq!(evaluated(script).ok(), Some([0xab_u8; 16]));
}

/// Nothing of the host is there: no console, no timers, no second clock, no loader, no
/// `quickjs-libc`. The key is assembled only when every one of them is missing.
#[test]
fn the_sandbox_offers_no_host_apis() {
    let script = "function getKey(){ \
                  var hosts = [typeof console, typeof setTimeout, typeof performance, \
                               typeof require, typeof process, typeof std, typeof os]; \
                  var missing = hosts.every(function(kind){ return kind === 'undefined'; }); \
                  return missing ? ['abababab','abababab','abababab','abababab'].join('') \
                                 : hosts.join(','); }";
    assert_eq!(evaluated(script).ok(), Some([0xab_u8; 16]));
}

/// A budget whose clock is out of the way, so the other limits are what is tested.
fn without_deadline(ticks: u32) -> Budget {
    Budget {
        ticks,
        deadline: Instant::now() + Duration::from_secs(60),
    }
}

/// RD-1560-38: the engine ends an endless loop itself, at its deadline, on whatever thread runs
/// it -- here the test's own: no sandbox thread, no `timeout` around it. The work budget is out
/// of reach, so the clock is what ends it.
#[test]
fn an_endless_loop_ends_at_its_deadline_without_the_sandbox_thread() {
    let time = Duration::from_millis(200);
    let started = Instant::now();
    let ended = evaluate_jk(
        "function getKey(){ while(true){} }",
        Budget {
            ticks: u32::MAX,
            deadline: started + time,
        },
    );
    let took = started.elapsed();
    let error = ended.expect_err("an endless loop has no result");
    assert!(error.to_string().contains("interrupted"), "{error:#}");
    assert!(took >= time, "ended by its deadline, not before: {took:?}");
    assert!(
        took < time + Duration::from_secs(2),
        "ended at its deadline: {took:?}"
    );
}

/// The work budget ends a loop deterministically, long before the clock would, and a script that
/// a real page could send still runs to its end.
#[test]
fn the_work_budget_ends_a_loop_long_before_its_deadline() {
    let started = Instant::now();
    let error = evaluate_jk(
        "function getKey(){ var n=0; while(true){ n=n+1; } }",
        without_deadline(MAX_JS_TICKS),
    )
    .expect_err("an endless loop has no result");
    assert!(error.to_string().contains("interrupted"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(10));

    // A script cannot catch the interruption and carry on.
    let caught = "function getKey(){ for(;;){ try { while(true){} } catch (e) {} } }";
    assert!(evaluate_jk(caught, without_deadline(MAX_JS_TICKS)).is_err());

    // Five times Boa's loop budget is refused; a fifth of it is not.
    let long = "function getKey(){ for (var i=0; i<50000; i++){} return i; }";
    assert!(evaluate_jk(long, without_deadline(MAX_JS_TICKS)).is_err());
    let short = "function getKey(){ var s=''; for (var i=0; i<2000; i++){ \
                 if (s.length < 32) { s = s + 'ab'; } } return s; }";
    assert_eq!(
        evaluate_jk(short, without_deadline(MAX_JS_TICKS)).expect("a short loop"),
        "ab".repeat(16)
    );
}

/// Deep recursion is the engine's `RangeError`, never an overflow of the thread's stack.
#[test]
fn deep_recursion_is_refused_by_the_engine() {
    let error = evaluate_jk(
        "function getKey(){ return 1 + getKey(); }",
        without_deadline(u32::MAX),
    )
    .expect_err("unbounded recursion has no result");
    assert!(
        error
            .to_string()
            .contains("Maximum call stack size exceeded"),
        "{error:#}"
    );
}

/// A script that fills its heap ends at the heap limit, not by taking the process's memory.
#[test]
fn a_script_that_fills_its_heap_ends_at_the_memory_limit() {
    let error = evaluate_jk(
        "function getKey(){ var kept=[]; for(;;){ kept.push(new Array(100000).fill(kept.length)); } }",
        without_deadline(u32::MAX),
    )
    .expect_err("an exhausted heap has no result");
    let text = error.to_string();
    assert!(
        text.contains("out of memory") || text.contains("Allocation"),
        "{error:#}"
    );
}

/// A literal is the key only where the script returns it untouched. In every other script it is
/// what the evaluation makes of it.
#[test]
fn a_literal_the_script_still_works_on_is_evaluated_and_not_read() {
    for script in [
        // Reversed, cut together, replaced, and picked from two.
        "function f(){ return 'babababababababababababababababa'.split('').reverse().join(''); }",
        "function f(){ var k='cdabababababababababababababababab'.slice(2); \
         return k.length === 32 ? k : 'cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd'; }",
        "function f(){ return 'cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd'.replace(/cd/g, 'ab'); }",
        "function f(){ var id='0123456789abcdef0123456789abcdef'; \
         return 'abababababababababababababababab'; }",
        // A literal nobody returns.
        "function f(){ /* '0123456789abcdef0123456789abcdef' */ \
         return ['abababab','abababab','abababab','abababab'].join(''); }",
        // A name set without `var`, as an ordinary page script may.
        "function f(){ key = 'abababababababababababababababab'; return key; }",
        // `f` is the function that is called, whatever stands before it.
        "function half(){ return 'abababababababab'; } function f(){ return half() + half(); }",
    ] {
        assert_eq!(
            extract_static_key(script).expect("not an error"),
            None,
            "{script}"
        );
        assert_eq!(evaluated(script).ok(), Some([0xab_u8; 16]), "{script}");
    }
}

/// A function assigned to a name is called like a declared one, whatever else the script does.
#[test]
fn a_function_assigned_to_a_name_is_evaluated_too() {
    for script in [
        // The literal still changed, and returned untouched after other statements.
        "var f = function(){ var k = 'babababababababababababababababa'; \
         return k.split('').reverse().join(''); };",
        "var f = function(){ var unused = 1; return 'abababababababababababababababab'; };",
        "let getKey = function(){ var unused = 1; return 'abababababababababababababababab'; };",
        "const f=function key(){ var unused = 1; return 'abababababababababababababababab'; }",
        "f = function(){ var unused = 1; return 'abababababababababababababababab'; }",
        "var f = () => 'abababab' + 'abababab' + 'abababab' + 'abababab';",
        // `f` before every other one.
        "var half = function(){ return 'abababababababab'; }; \
         var f = function(){ return half() + half(); };",
        // Then the first declared one, wherever the assigned ones stand.
        "var rev = function(s){ return s.split('').reverse().join(''); }; \
         function getKey(){ return rev('babababababababa') + rev('babababababababa'); }",
        // Then the first assigned one.
        "var getKey = function(){ return half() + half(); }; \
         var half = function(){ return 'abababababababab'; };",
        // A declaration only the assigned function knows is not the one to call.
        "var getKey = function(){ function half(){ return 'abababababababab'; } \
         return half() + half(); };",
        // An `f` only the key's own function knows is not the one to call.
        "function getKey(){ var f = function(part){ return part + part; }; \
         return f(f('abababab')); }",
        // Neither is a method.
        "var o = {}; o.half = function(){ return 'abababababababab'; }; \
         function getKey(){ return o.half() + o.half(); }",
    ] {
        assert_eq!(
            extract_static_key(script).expect("not an error"),
            None,
            "{script}"
        );
        assert_eq!(evaluated(script).ok(), Some([0xab_u8; 16]), "{script}");
    }
}

/// The plain forms need no evaluation, however they are spaced and quoted.
#[test]
fn a_literal_returned_untouched_is_read_in_every_plain_form() {
    for script in [
        "function f(){return'abababababababababababababababab'}",
        "function getKey ( ) {\r\n  return \"ABABABABABABABABABABABABABABABAB\" ;\r\n};",
        "var f = function(){ return 'abababababababababababababababab'; };",
    ] {
        assert_eq!(
            extract_static_key(script).expect("a plain form"),
            Some([0xab_u8; 16]),
            "{script}"
        );
    }
    // A line break after `return` ends the statement: this function returns nothing.
    assert_eq!(
        extract_static_key("function f(){ return\n'abababababababababababababababab'; }")
            .expect("not an error"),
        None
    );
}

#[test]
fn a_literal_of_another_length_is_no_key() {
    let sixty_four = format!("function getKey(){{ return '{}'; }}", "ab".repeat(32));
    assert_eq!(
        extract_static_key(&sixty_four).expect("no literal key, not an error"),
        None,
        "a 64-digit literal is not a 128-bit key and must not be cut in half"
    );
    // It is then evaluated, and the 64-digit result is refused with a reason.
    let error = evaluated(&sixty_four).expect_err("a 64-digit result is not a key");
    assert!(
        error.to_string().contains("128-bit hexadecimal key"),
        "{error}"
    );
}

#[tokio::test]
async fn a_payload_under_a_static_key_decrypts_to_its_links() {
    let links = "https://example.com/a.rar\r\nhttps://example.com/b.rar";
    let text = decrypt(&crypted(links), KEY_HEX)
        .await
        .expect("a well-formed payload");
    assert_eq!(text, links);
    let wrapped = format!("function f(){{ return '{KEY_HEX}'; }}");
    assert_eq!(
        decrypt(&crypted(links), &wrapped)
            .await
            .expect("a jk script"),
        links
    );
}

/// RD-1260-10: the service answers a refused `jk` with a code of its own, so the refusal has to
/// be told apart from a payload that does not decrypt -- and it has to win over one.
#[tokio::test]
async fn a_refused_jk_is_a_key_refusal_whatever_the_payload() {
    for jk in [
        "function getKey(){ while(true){} }",
        "no function and no key",
        "",
    ] {
        let refusal = decrypt("not base64 at all!", jk)
            .await
            .expect_err("a jk the sandbox refuses");
        assert_eq!(refusal.kind, RefusalKind::InvalidKey, "{jk:?}");
    }
}

/// The published example for this format encrypts without PKCS#7: its last block is filled with
/// zero bytes, and a text that ends with a block gets nothing added.
#[test]
fn a_payload_filled_with_zero_bytes_decrypts_to_its_links() {
    let key = [0xab_u8; 16];
    let links = "https://example.com/a.rar\r\nhttps://example.com/b.rar";
    for length in 0..16 {
        let text = format!("{links}{}", "x".repeat(length));
        let mut filled = text.clone().into_bytes();
        filled.resize(text.len().next_multiple_of(16), 0);
        assert_eq!(
            decrypt_with(&crypted_as_is(&filled), &key).expect("a filled block"),
            text
        );
        // Filled and then padded as well: the zero bytes are no part of the last address.
        let both = String::from_utf8(filled).expect("text");
        assert_eq!(
            decrypt_with(&crypted(&both), &key).expect("filled and padded"),
            text
        );
    }
}

/// Without PKCS#7 to vouch for the key, only text that names a link counts as decrypted.
#[test]
fn a_payload_without_padding_is_taken_only_as_text_with_a_link() {
    let key = [0xab_u8; 16];
    let payload = crypted_as_is(b"https://example.com/a.rar\0\0\0\0\0\0\0");
    assert!(decrypt_with(&payload, &key).is_ok());
    for wrong in 0..=255_u8 {
        if wrong != 0xab {
            let refusal = decrypt_with(&payload, &[wrong; 16]).expect_err("another key");
            assert_eq!(refusal.kind, RefusalKind::InvalidPayload, "{wrong}");
        }
    }
    let mut a_block_too_many = b"https://example.com/a.rar".to_vec();
    a_block_too_many.resize(48, 0);
    for text in [
        &b"no address here\0"[..],
        &b"https://example.com/a\0b.rar\0\0\0\0\0"[..],
        &b"https://example.com/\x07.rar\0\0\0\0\0\0\0"[..],
        &a_block_too_many[..],
        &[0; 16][..],
        &[][..],
    ] {
        let refusal = decrypt_with(&crypted_as_is(text), &key).expect_err("no text with a link");
        assert_eq!(refusal.kind, RefusalKind::InvalidPayload, "{text:?}");
    }
}

#[test]
fn a_bad_payload_is_refused_as_one_and_says_nothing_else() {
    let key = [0xab_u8; 16];
    let refusal = decrypt_with("bm90IHBhZGRlZCBjb3JyZWN0bHkh", &key).expect_err("bad padding");
    assert_eq!(refusal.kind, RefusalKind::InvalidPayload);
    let refusal = decrypt_with("%%%", &key).expect_err("not base64");
    assert_eq!(refusal.kind, RefusalKind::InvalidPayload);
    let oversized = "A".repeat(MAX_CRYPTED_BYTES * 2 + 4);
    let refusal = decrypt_with(&oversized, &key).expect_err("too large");
    assert_eq!(refusal.kind, RefusalKind::TooLarge);
}
