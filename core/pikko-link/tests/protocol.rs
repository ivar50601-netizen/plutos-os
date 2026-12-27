//! Framing, the questions' time rules, the keys store and the handshakes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use pikko_agent::secrets::MemoryStore;
use pikko_agent::secrets::SecretStore;
use pikko_link::allow::Level;
use pikko_link::frame::{self, Joined, MAX_MESSAGE, PIECE, Reassembler};
use pikko_link::noise::{self, Channel};
use pikko_link::questions::{
    ALREADY_ANSWERED, APPROVE_ON_COMPUTER, NOT_SHOWN, Questions, TOO_LATE,
};
use pikko_link::store::{PushPlatform, PushToken, SECRET_NAME, Store, hex, unhex};
use proptest::prelude::*;
use uuid::Uuid;

proptest! {
    #[test]
    fn any_message_splits_and_joins_back(len in 0usize..200_000, seed in any::<u8>()) {
        let msg: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_add(seed)).collect();
        let pieces = frame::split(&msg);
        prop_assert!(pieces.iter().all(|p| p.len() <= PIECE + 1));
        let mut r = Reassembler::default();
        let mut out = None;
        for (i, p) in pieces.iter().enumerate() {
            match r.push(p) {
                Joined::More => prop_assert!(i + 1 < pieces.len()),
                Joined::Whole(w) => { prop_assert_eq!(i + 1, pieces.len()); out = Some(w); }
                Joined::Bad => prop_assert!(false),
            }
        }
        prop_assert_eq!(out.unwrap(), msg);
    }

    #[test]
    fn garbage_never_parses_as_a_frame_it_should_not(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = frame::parse(&bytes);
    }
}

#[test]
fn a_message_over_the_limit_or_a_bad_flag_is_bad() {
    let mut r = Reassembler::default();
    assert_eq!(r.push(&[]), Joined::Bad);
    assert_eq!(r.push(&[2, 1, 2]), Joined::Bad);
    let big = vec![1u8; PIECE];
    let mut p = vec![1u8];
    p.extend(&big);
    let mut bad = false;
    for _ in 0..(MAX_MESSAGE / PIECE + 2) {
        if r.push(&p) == Joined::Bad {
            bad = true;
            break;
        }
    }
    assert!(bad);
}

#[test]
fn frames_round_trip() {
    let h = frame::handshake_frame(frame::KIND_IK, 1, b"abc");
    assert_eq!(
        frame::parse(&h),
        Some(frame::Frame::Handshake {
            kind: 1,
            step: 1,
            noise: b"abc"
        })
    );
    let t = frame::transport_frame(b"xyz");
    assert_eq!(frame::parse(&t), Some(frame::Frame::Transport(b"xyz")));
    assert_eq!(frame::parse(&[]), None);
    assert_eq!(frame::parse(&[9, 9, 9]), None);
}

#[test]
fn an_answer_that_never_reached_agentd_can_be_given_again() {
    let t0 = Instant::now();
    let mut q = Questions::new(Duration::from_secs(600));
    let id = Uuid::new_v4();
    q.opened(id, t0);
    assert_eq!(q.take_for_answer(id, true, t0), Ok(()));
    assert_eq!(q.take_for_answer(id, true, t0), Err(ALREADY_ANSWERED));
    q.reopen(id);
    assert!(q.is_open(id));
    // It keeps the time it had: the clock did not start again.
    assert!(q.remaining(id, t0 + Duration::from_secs(590)).is_some());
    assert!(q.remaining(id, t0 + Duration::from_secs(601)).is_none());
    assert_eq!(q.take_for_answer(id, true, t0), Ok(()));
    // One that agentd or the computer closed is not brought back.
    let id2 = Uuid::new_v4();
    q.opened(id2, t0);
    q.closed(id2, t0);
    q.reopen(id2);
    assert_eq!(q.take_for_answer(id2, true, t0), Err(ALREADY_ANSWERED));
    // Nor one that was never taken, or that ran out of time.
    q.reopen(Uuid::new_v4());
    let id3 = Uuid::new_v4();
    q.opened(id3, t0);
    assert_eq!(q.take_for_answer(id3, true, t0), Ok(()));
    q.reopen(id3);
    assert_eq!(
        q.take_for_answer(id3, true, t0 + Duration::from_secs(601)),
        Err(TOO_LATE)
    );
}

#[test]
fn a_question_agentd_settled_is_not_brought_back_by_a_late_failure() {
    let t0 = Instant::now();
    let mut q = Questions::new(Duration::from_secs(600));
    let id = Uuid::new_v4();
    q.opened(id, t0);
    assert_eq!(q.take_for_answer(id, true, t0), Ok(()));
    // agentd ran the answer and closed the question; the phone's call then
    // timed out, which asks for the question to be put back.
    q.closed(id, t0);
    q.reopen(id);
    assert!(!q.is_open(id));
    assert_eq!(q.take_for_answer(id, true, t0), Err(ALREADY_ANSWERED));
    // Nor does it expire later as if nobody had answered.
    assert!(q.sweep(t0 + Duration::from_secs(601)).is_empty());
}

#[test]
fn a_question_takes_one_answer_only() {
    let t0 = Instant::now();
    let mut q = Questions::new(Duration::from_secs(600));
    let id = Uuid::new_v4();
    q.opened(id, t0);
    assert_eq!(q.take_for_answer(id, true, t0), Ok(()));
    assert_eq!(q.take_for_answer(id, true, t0), Err(ALREADY_ANSWERED));
    // Closing from the computer is the same.
    let id2 = Uuid::new_v4();
    q.opened(id2, t0);
    q.closed(id2, t0);
    assert_eq!(q.take_for_answer(id2, true, t0), Err(ALREADY_ANSWERED));
    // And it stays closed even if agentd's event is replayed.
    q.opened(id, t0);
    assert_eq!(q.take_for_answer(id, true, t0), Err(ALREADY_ANSWERED));
}

#[test]
fn a_question_expires_after_ten_minutes() {
    let t0 = Instant::now();
    let mut q = Questions::new(Duration::from_secs(600));
    let id = Uuid::new_v4();
    q.opened(id, t0);
    assert!(q.remaining(id, t0 + Duration::from_secs(599)).is_some());
    assert_eq!(
        q.take_for_answer(id, true, t0 + Duration::from_secs(600)),
        Err(TOO_LATE)
    );
    // Seeing it again later does not give it a new life.
    q.opened(id, t0 + Duration::from_secs(700));
    assert_eq!(
        q.take_for_answer(id, true, t0 + Duration::from_secs(700)),
        Err(TOO_LATE)
    );
    // The sweep reports what ran out, once.
    let id2 = Uuid::new_v4();
    q.opened(id2, t0);
    assert_eq!(q.sweep(t0 + Duration::from_secs(601)), vec![id2]);
    assert!(q.sweep(t0 + Duration::from_secs(602)).is_empty());
}

#[test]
fn an_unknown_or_unshown_question_cannot_be_answered() {
    let t0 = Instant::now();
    let mut q = Questions::new(Duration::from_secs(600));
    let id = Uuid::new_v4();
    assert_eq!(q.take_for_answer(id, true, t0), Err(NOT_SHOWN));
    q.opened(id, t0);
    assert_eq!(q.take_for_answer(id, false, t0), Err(NOT_SHOWN));
    assert!(q.is_open(id), "refusing does not use it up");
    assert_eq!(q.take_for_answer(id, true, t0), Ok(()));
}

fn pair_up(secret_a: [u8; 32], secret_b: [u8; 32]) -> Option<(String, String, Channel, Channel)> {
    let room = [5u8; 16];
    let computer = noise::generate().unwrap();
    let phone = noise::generate().unwrap();
    let mut c = noise::pair_responder(&computer.private, &secret_a, &room).unwrap();
    let mut p = noise::pair_initiator(&phone.private, &secret_b, &room).unwrap();
    let m1 = noise::write(&mut p, &[]).unwrap();
    noise::read(&mut c, &m1).unwrap();
    let m2 = noise::write(&mut c, b"hi").unwrap();
    noise::read(&mut p, &m2).unwrap();
    let m3 = noise::write(&mut p, b"Pixel").unwrap();
    // A wrong secret fails here.
    noise::read(&mut c, &m3).ok()?;
    let (cc, pc) = (
        noise::compare_code(c.get_handshake_hash()),
        noise::compare_code(p.get_handshake_hash()),
    );
    Some((
        cc,
        pc,
        Channel::new(c.into_transport_mode().unwrap()),
        Channel::new(p.into_transport_mode().unwrap()),
    ))
}

#[test]
fn pairing_needs_the_qr_secret_and_both_sides_get_the_same_code() {
    let (cc, pc, mut c, mut p) = pair_up([1; 32], [1; 32]).expect("same secret");
    assert_eq!(cc, pc);
    assert_eq!(cc.len(), 4);
    assert!(cc.chars().all(|ch| ch.is_ascii_digit()));
    let sealed = p.seal(b"hello").unwrap();
    assert_eq!(c.open(&sealed).unwrap(), b"hello");
    assert!(pair_up([1; 32], [2; 32]).is_none(), "a wrong secret fails");
}

#[test]
fn a_replayed_or_changed_message_does_not_open() {
    let (_, _, mut c, mut p) = pair_up([3; 32], [3; 32]).unwrap();
    let m1 = p.seal(b"one").unwrap();
    let m2 = p.seal(b"two").unwrap();
    assert!(c.open(&m1).is_ok());
    assert!(c.open(&m1).is_err(), "a repeat");
    assert!(c.open(&m2).is_ok());
    let mut m3 = p.seal(b"three").unwrap();
    m3[0] ^= 1;
    assert!(c.open(&m3).is_err(), "a changed message");
}

#[test]
fn a_handshake_for_one_room_fails_in_another() {
    let computer = noise::generate().unwrap();
    let phone = noise::generate().unwrap();
    let mut p = noise::ik_initiator(&phone.private, &computer.public, &[1; 16]).unwrap();
    let mut c = noise::ik_responder(&computer.private, &[2; 16]).unwrap();
    let m1 = noise::write(&mut p, &[]).unwrap();
    assert!(noise::read(&mut c, &m1).is_err());
}

/// A keyring that can fail to answer, as when its unlock prompt is dismissed.
struct FlakyKeyring {
    inner: MemoryStore,
    fail_reads: std::sync::atomic::AtomicBool,
}

impl SecretStore for FlakyKeyring {
    fn get(&self, name: &str) -> Option<String> {
        self.inner.get(name)
    }
    fn read(&self, name: &str) -> Result<Option<String>, pikko_agent::secrets::SecretError> {
        if self.fail_reads.load(std::sync::atomic::Ordering::SeqCst) {
            Err(pikko_agent::secrets::SecretError("no answer".into()))
        } else {
            Ok(self.inner.get(name))
        }
    }
    fn set(&self, name: &str, value: &str) -> Result<(), pikko_agent::secrets::SecretError> {
        self.inner.set(name, value)
    }
}

#[test]
fn a_keyring_that_does_not_answer_does_not_forget_the_phones() {
    let keyring = Arc::new(FlakyKeyring {
        inner: MemoryStore::default(),
        fail_reads: false.into(),
    });
    let store = Store::open(keyring.clone()).unwrap();
    let key = store.public_key();
    store
        .add_phone("Pixel 8", &[9u8; 32], &[4u8; 65], Level::ViewAndApprove)
        .unwrap();
    let before = keyring.inner.get(SECRET_NAME).unwrap();
    // The keyring gives no answer: opening says so, and changes nothing.
    keyring
        .fail_reads
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let err = Store::open(keyring.clone()).err().expect("an error");
    assert!(err.to_string().contains("keyring"), "{err}");
    assert_eq!(keyring.inner.get(SECRET_NAME).unwrap(), before);
    // When it answers again, the phones and the key are still there.
    keyring
        .fail_reads
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let again = Store::open(keyring.clone()).unwrap();
    assert_eq!(again.phones().len(), 1);
    assert_eq!(again.public_key(), key);
}

#[test]
fn a_saved_record_that_cannot_be_read_is_kept_aside_and_the_link_starts_afresh() {
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(SECRET_NAME, "{ not json").unwrap();
    let store = Store::open(secrets.clone()).unwrap();
    assert!(store.phones().is_empty(), "the phones are paired again");
    assert_eq!(
        secrets.get(&format!("{SECRET_NAME}.bad")).unwrap(),
        "{ not json"
    );
    // The new record is good, and a second damage keeps the first copy.
    assert!(Store::open(secrets.clone()).is_ok());
    secrets.set(SECRET_NAME, "{ again").unwrap();
    Store::open(secrets.clone()).unwrap();
    assert_eq!(
        secrets.get(&format!("{SECRET_NAME}.bad")).unwrap(),
        "{ not json"
    );
    assert_eq!(
        secrets.get(&format!("{SECRET_NAME}.bad.1")).unwrap(),
        "{ again"
    );
    // Nothing saved at all is a first start, as before.
    assert!(Store::open(Arc::new(MemoryStore::default())).is_ok());
}

#[test]
fn a_record_that_is_not_text_is_kept_aside_as_bytes_and_the_link_starts_afresh() {
    // The keyring hands back non-text records as NOT_TEXT and hex.
    let bytes = vec![0xff, 0xfe, 0x00, 0x41];
    let text = pikko_agent::secrets::text_or_hex(bytes);
    assert_eq!(text, "not-text:fffe0041");
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(SECRET_NAME, &text).unwrap();
    let store = Store::open(secrets.clone()).unwrap();
    assert!(store.phones().is_empty());
    assert_eq!(
        secrets.get(&format!("{SECRET_NAME}.bad")).unwrap(),
        "not-text:fffe0041"
    );
    // Text is returned as it is.
    assert_eq!(pikko_agent::secrets::text_or_hex(b"ok".to_vec()), "ok");
}

#[test]
fn twenty_old_copies_say_so_and_change_nothing() {
    let secrets = Arc::new(MemoryStore::default());
    for n in 0..20 {
        let name = if n == 0 {
            format!("{SECRET_NAME}.bad")
        } else {
            format!("{SECRET_NAME}.bad.{n}")
        };
        secrets.set(&name, "old").unwrap();
    }
    secrets.set(SECRET_NAME, "{ not json").unwrap();
    let err = Store::open(secrets.clone()).err().expect("an error");
    assert!(err.to_string().contains("20 old copies"), "{err}");
    assert_eq!(secrets.get(SECRET_NAME).unwrap(), "{ not json");
}

#[test]
fn a_damaged_record_that_cannot_be_kept_is_left_alone() {
    struct NoRoom(MemoryStore);
    impl SecretStore for NoRoom {
        fn get(&self, name: &str) -> Option<String> {
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), pikko_agent::secrets::SecretError> {
            if name.contains(".bad") {
                Err(pikko_agent::secrets::SecretError("full".into()))
            } else {
                self.0.set(name, value)
            }
        }
    }
    let secrets = Arc::new(NoRoom(MemoryStore::default()));
    secrets.0.set(SECRET_NAME, "{ not json").unwrap();
    let err = Store::open(secrets.clone()).err().expect("an error");
    assert!(err.to_string().contains("left them as they are"), "{err}");
    assert_eq!(secrets.get(SECRET_NAME).unwrap(), "{ not json");
}

#[test]
fn the_store_keeps_phones_in_the_secret_store_and_removing_all_changes_the_key() {
    let secrets = Arc::new(MemoryStore::default());
    let store = Store::open(secrets.clone()).unwrap();
    let key = store.public_key();
    let phone = store
        .add_phone("Pixel 8", &[9u8; 32], &[4u8; 65], Level::ViewAndApprove)
        .unwrap();
    // The approval key is kept with the phone, as base64 of the 65 bytes.
    assert_eq!(phone.approval_key.len(), 88);
    // A second store over the same secrets sees the same computer and phone.
    let again = Store::open(secrets.clone()).unwrap();
    assert_eq!(again.public_key(), key);
    assert_eq!(again.phones(), vec![phone.clone()]);
    // The phone's room is not the pairing room and is 16 random bytes.
    assert_eq!(unhex(&phone.room).unwrap().len(), 16);
    assert!(again.set_level(&phone.id, Level::ViewOnly).unwrap());
    assert_eq!(again.phone(&phone.id).unwrap().level, Level::ViewOnly);
    assert!(again.remove(&phone.id).unwrap());
    assert!(!again.remove(&phone.id).unwrap());
    again
        .add_phone("A", &[1u8; 32], &[4u8; 65], Level::ViewOnly)
        .unwrap();
    again
        .add_phone("B", &[2u8; 32], &[4u8; 65], Level::ViewOnly)
        .unwrap();
    assert_eq!(again.remove_all().unwrap().len(), 2);
    assert_ne!(again.public_key(), key);
    assert!(again.phones().is_empty());
    assert_eq!(
        Store::open(secrets).unwrap().public_key(),
        again.public_key()
    );
    assert_eq!(hex(&[0, 255]), "00ff");
}

#[test]
fn the_same_phone_pairing_twice_has_one_record() {
    let store = Store::open(Arc::new(MemoryStore::default())).unwrap();
    store
        .add_phone("A", &[7u8; 32], &[4u8; 65], Level::ViewAndApprove)
        .unwrap();
    store
        .add_phone("A again", &[7u8; 32], &[4u8; 65], Level::ViewAndApprove)
        .unwrap();
    assert_eq!(store.phones().len(), 1);
}

fn token(platform: PushPlatform, t: &str) -> Option<PushToken> {
    Some(PushToken {
        platform,
        token: t.into(),
    })
}

#[test]
fn a_push_token_lives_in_the_phone_record_and_goes_with_it() {
    let secrets = Arc::new(MemoryStore::default());
    let store = Store::open(secrets.clone()).unwrap();
    let a = store
        .add_phone("A", &[1u8; 32], &[4u8; 65], Level::ViewAndApprove)
        .unwrap();
    assert_eq!(a.push, None, "a new phone has no address yet");
    assert!(
        store
            .set_push_token(&a.id, token(PushPlatform::Apns, "abc123"))
            .unwrap()
    );
    assert!(
        !store
            .set_push_token("nobody", token(PushPlatform::Fcm, "x"))
            .unwrap(),
        "no such phone"
    );
    // A restart (a second store over the same secrets) still has it.
    let again = Store::open(secrets.clone()).unwrap();
    assert_eq!(
        again.phone(&a.id).unwrap().push,
        token(PushPlatform::Apns, "abc123")
    );
    // Forgetting it, then removing the phone, leaves nothing of it saved.
    assert!(again.set_push_token(&a.id, None).unwrap());
    assert!(!secrets.get(SECRET_NAME).unwrap().contains("abc123"));
    again
        .set_push_token(&a.id, token(PushPlatform::Fcm, "def456"))
        .unwrap();
    assert!(again.remove(&a.id).unwrap());
    assert!(!secrets.get(SECRET_NAME).unwrap().contains("def456"));
    // Remove all too.
    let b = again
        .add_phone("B", &[2u8; 32], &[4u8; 65], Level::ViewOnly)
        .unwrap();
    again
        .set_push_token(&b.id, token(PushPlatform::Apns, "ghi789"))
        .unwrap();
    again.remove_all().unwrap();
    assert!(!secrets.get(SECRET_NAME).unwrap().contains("ghi789"));
}

#[test]
fn a_push_token_is_never_printed() {
    let store = Store::open(Arc::new(MemoryStore::default())).unwrap();
    let a = store
        .add_phone("A", &[1u8; 32], &[4u8; 65], Level::ViewAndApprove)
        .unwrap();
    store
        .set_push_token(&a.id, token(PushPlatform::Fcm, "secret-ish-token"))
        .unwrap();
    let phone = store.phone(&a.id).unwrap();
    let shown = format!("{phone:?} {:?}", phone.push);
    assert!(!shown.contains("secret-ish-token"), "{shown}");
    assert!(shown.contains("fcm"));
}

#[test]
fn a_record_saved_before_protocol_3_still_reads_and_saves_without_a_token_field() {
    let secrets = Arc::new(MemoryStore::default());
    let fresh = Store::open(secrets.clone()).unwrap();
    let key = hex(&fresh.private_key());
    let public = hex(&fresh.public_key());
    // Exactly what a protocol 2 link wrote.
    let old = serde_json::json!({"v": 1, "private": key, "public": public, "phones": [{
        "id": "0123456789abcdef", "name": "Pixel 8", "public_key": "09".repeat(32),
        "room": "aa".repeat(16), "level": "view_and_approve", "paired_unix": 5,
        "approval_key": "BAAA",
    }]});
    secrets.set(SECRET_NAME, &old.to_string()).unwrap();
    let store = Store::open(secrets.clone()).unwrap();
    assert_eq!(store.phones().len(), 1);
    assert_eq!(store.phones()[0].push, None);
    assert!(!secrets.get(SECRET_NAME).unwrap().contains("push"));
}

/// A send, delete or spend on a web page is said yes to on the computer,
/// which shows the real button (Task 44f): a phone's yes is refused and the
/// question stays open; its no still counts.
#[test]
fn a_web_send_is_approved_on_the_computer_only() {
    let t0 = Instant::now();
    let mut q = Questions::new(Duration::from_secs(600));
    let web = Uuid::new_v4();
    q.opened(web, t0);
    q.details(
        web,
        &[
            "This is on mail.example.com.".to_string(),
            APPROVE_ON_COMPUTER.to_string(),
        ],
    );
    assert_eq!(q.phone_may_approve(web), Err(APPROVE_ON_COMPUTER));
    assert!(q.remaining(web, t0).is_some(), "still open");
    assert_eq!(
        q.take_for_answer(web, true, t0),
        Ok(()),
        "a no may close it"
    );
    let other = Uuid::new_v4();
    q.opened(other, t0);
    q.details(
        other,
        &["Check the screen on your computer before you approve.".to_string()],
    );
    assert_eq!(q.phone_may_approve(other), Ok(()));
}
