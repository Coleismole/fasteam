use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Sender};

use super::*;
use crate::proto::{put_bytes, put_int};
use crate::testing::{token_with, Random, STEAM_ID};
use crate::MockService;

/// No waiting between two polls.
const FAST: Pace = Pace {
    min: Duration::ZERO,
    max: Duration::ZERO,
    limit: Duration::from_secs(60),
};
const PASSWORD: &str = "Marker-Password-77";
const CODE: &str = "AB12C";
const URL: &[u8] = b"https://s.team/q/1/1";
const REQUEST: &[u8] = &[1, 2, 3];

type Reply = Result<(i32, Vec<u8>), CallError>;

/// Plays back answers in order, and repeats the last one. Notes everything that was sent.
struct Script<'a> {
    replies: VecDeque<Reply>,
    calls: Vec<(Method, Vec<u8>)>,
    /// Called during each call with its number, from 1.
    during: &'a mut dyn FnMut(usize),
}

impl Service for Script<'_> {
    fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError> {
        self.calls.push((method, message.as_bytes().to_vec()));
        (self.during)(self.calls.len());
        let reply = if self.replies.len() > 1 {
            self.replies.pop_front().unwrap()
        } else {
            self.replies[0].clone()
        };
        reply.map(|(eresult, body)| Answer {
            eresult,
            body: Secret::from_vec(body),
        })
    }
}

/// A step in a form that can be compared. Holds no secret.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Working,
    Qr(String, bool),
    Guard {
        ways: u8,
        note: Note,
        code: i32,
        seen: bool,
    },
    Done,
    Failed(Note, i32),
}

fn look(step: &Step) -> Seen {
    match step {
        Step::View(v) => {
            assert_eq!((v.attempt, v.expires_days), (0, -1));
            assert!(v.account.is_empty());
            assert_eq!(v.stage == Stage::Qr, !v.url.is_empty());
            match v.stage {
                Stage::Working => Seen::Working,
                Stage::Qr => Seen::Qr(v.url.clone(), v.seen),
                Stage::Guard => Seen::Guard {
                    ways: v.ways,
                    note: v.note,
                    code: v.code,
                    seen: v.seen,
                },
                other => panic!("{other:?}"),
            }
        }
        Step::Done(_) => Seen::Done,
        Step::Failed { note, code } => Seen::Failed(*note, *code),
    }
}

fn qr(url: &[u8], seen: bool) -> Seen {
    Seen::Qr(String::from_utf8(url.to_vec()).unwrap(), seen)
}

fn guard(ways: u8) -> Seen {
    wrong(ways, 0)
}

/// `code` is the result of a wrong code, or 0.
fn wrong(ways: u8, code: i32) -> Seen {
    let note = if code == 0 { Note::None } else { Note::BadCode };
    Seen::Guard {
        ways,
        note,
        code,
        seen: false,
    }
}

fn password_start() -> Start {
    Start::Password {
        account: "someone".into(),
        password: Secret::from_vec(PASSWORD.into()),
    }
}

fn code(kind: CodeKind) -> Input {
    Input::Code {
        kind,
        code: Secret::from_vec(CODE.into()),
    }
}

struct Outcome {
    steps: Vec<Seen>,
    calls: Vec<(Method, Vec<u8>)>,
    session: Option<Session>,
    hints: Vec<String>,
}

impl Outcome {
    fn methods(&self) -> Vec<Method> {
        self.calls.iter().map(|(method, _)| *method).collect()
    }

    fn sent(&self, method: Method) -> Vec<&[u8]> {
        let calls = self.calls.iter().filter(|(m, _)| *m == method);
        calls.map(|(_, message)| &message[..]).collect()
    }

    fn end(&self) -> &Seen {
        self.steps.last().unwrap()
    }
}

/// `react` sees each step and can send something in return.
fn play_with(
    replies: Vec<Reply>,
    start: Start,
    pace: &Pace,
    during: &mut dyn FnMut(usize),
    input: &Receiver<Input>,
    react: &mut dyn FnMut(&Seen),
) -> Outcome {
    let mut service = Script {
        replies: replies.into(),
        calls: vec![],
        during,
    };
    let (mut steps, mut session, mut hints) = (vec![], None, vec![]);
    run(&mut service, start, input, pace, &mut |step| {
        let seen = look(&step);
        react(&seen);
        steps.push(seen);
        match step {
            Step::View(view) => hints.push(view.hint),
            Step::Done(s) => session = Some(s),
            Step::Failed { .. } => {}
        }
    });
    Outcome {
        steps,
        calls: service.calls,
        session,
        hints,
    }
}

fn play(replies: Vec<Reply>, start: Start) -> Outcome {
    let (_open, input) = channel();
    play_with(replies, start, &FAST, &mut |_| {}, &input, &mut |_| {})
}

/// Sends a code when it is asked for the first time, and again after a wrong one.
fn play_codes(replies: Vec<Reply>, kind: CodeKind, pace: &Pace) -> Outcome {
    let (send, input) = channel();
    let mut asked = false;
    let mut react = |seen: &Seen| {
        if let Seen::Guard { note, .. } = seen {
            if !asked || *note == Note::BadCode {
                asked = true;
                send.send(code(kind)).unwrap();
            }
        }
    };
    let start = password_start();
    play_with(replies, start, pace, &mut |_| {}, &input, &mut react)
}

// ---- answers ----

fn message(fill: impl FnOnce(&mut Secret)) -> Vec<u8> {
    let mut out = Secret::with_capacity(64);
    fill(&mut out);
    out.as_bytes().to_vec()
}

fn result(eresult: i32) -> Reply {
    Ok((eresult, vec![]))
}

fn qr_begun(url: &[u8]) -> Reply {
    let body = message(|m| {
        put_int(m, 1, 1);
        put_bytes(m, 2, url);
        put_bytes(m, 3, REQUEST);
    });
    Ok((1, body))
}

fn key_with(modulus: &str, exponent: &str) -> Reply {
    let body = message(|m| {
        put_bytes(m, 1, modulus.as_bytes());
        put_bytes(m, 2, exponent.as_bytes());
        put_int(m, 3, 300);
    });
    Ok((1, body))
}

/// 1024 bits.
fn key() -> Reply {
    key_with(&"c5".repeat(128), "010001")
}

fn password_begun(guards: &[(u64, &str)]) -> Reply {
    let body = message(|m| {
        put_int(m, 1, 1);
        put_bytes(m, 2, REQUEST);
        for (kind, text) in guards {
            let guard = message(|m| {
                put_int(m, 1, *kind);
                put_bytes(m, 2, text.as_bytes());
            });
            put_bytes(m, 4, &guard);
        }
        put_int(m, 5, STEAM_ID);
    });
    Ok((1, body))
}

fn token_for(steam_id: u64, expires: u64) -> Vec<u8> {
    token_with(&format!(r#"{{"sub":"{steam_id}","exp":{expires}}}"#))
}

const FAR: u64 = 1 << 40;

fn signed_in() -> Reply {
    signed_in_as(&token_for(STEAM_ID, FAR), b"someone")
}

fn signed_in_as(token: &[u8], account: &[u8]) -> Reply {
    let body = message(|m| {
        put_bytes(m, 3, token);
        put_bytes(m, 4, b"access");
        put_bytes(m, 6, account);
        put_bytes(m, 7, b"guard data");
    });
    Ok((1, body))
}

fn agreement(field: u32) -> Vec<u8> {
    message(|m| put_bytes(m, field, b"https://example.com/"))
}

// ---- tests ----

#[test]
fn qr_from_the_click_to_the_session() {
    let seen = Ok((1, message(|m| put_int(m, 5, 1))));
    let got = play(
        vec![qr_begun(URL), result(1), seen.clone(), seen, signed_in()],
        Start::Qr,
    );
    let steps = [Seen::Working, qr(URL, false), qr(URL, true), Seen::Done];
    assert_eq!(got.steps, steps);
    assert_eq!(
        got.methods(),
        [&[Method::QrBegin][..], &[Method::Poll; 4]].concat()
    );
    let session = got.session.unwrap();
    assert_eq!((session.steam_id, session.expires), (STEAM_ID, FAR));
    assert_eq!(session.account.as_bytes(), b"someone\0");
    let token = [&token_for(STEAM_ID, FAR)[..], b"\0"].concat();
    assert!(session.token.as_bytes() == token);
}

#[test]
fn password_without_a_guard_polls_at_once() {
    // An interval of an hour, so only an immediate poll can end this in time.
    let slow = Pace {
        min: Duration::from_secs(3600),
        max: Duration::from_secs(3600),
        limit: Duration::from_secs(60),
    };
    for guards in [&[][..], &[(1, "")], &[(3, ""), (1, "")]] {
        let (_open, input) = channel();
        let replies = vec![key(), password_begun(guards), signed_in()];
        let got = play_with(
            replies,
            password_start(),
            &slow,
            &mut |_| {},
            &input,
            &mut |_| {},
        );
        assert_eq!(got.steps, [Seen::Working, Seen::Done]);
        let methods = [Method::PasswordKey, Method::PasswordBegin, Method::Poll];
        assert_eq!(got.methods(), methods);
        assert_eq!(got.calls[0].1, proto::password_key(b"someone").as_bytes());
    }
}

#[test]
fn guard_lists() {
    const ALL: u8 = WAY_EMAIL_CODE | WAY_APP_CODE | WAY_PHONE | WAY_EMAIL_LINK;
    let domain = "example.com";
    for (guards, ways, hint) in [
        (&[(2, domain)][..], WAY_EMAIL_CODE, domain),
        (&[(3, "")], WAY_APP_CODE, ""),
        (&[(4, "")], WAY_PHONE, ""),
        (&[(5, domain)], WAY_EMAIL_LINK, domain),
        (&[(3, "x"), (4, "y")], WAY_APP_CODE | WAY_PHONE, ""),
        (&[(6, ""), (2, domain)], WAY_EMAIL_CODE, domain),
        (&[(2, ""), (3, ""), (4, ""), (5, domain)], ALL, domain),
        // Hints that are not a domain.
        (&[(2, "a b")], WAY_EMAIL_CODE, ""),
        (&[(2, "a\u{202e}b")], WAY_EMAIL_CODE, ""),
        (&[(2, &"x".repeat(65))], WAY_EMAIL_CODE, ""),
    ] {
        let got = play(
            vec![key(), password_begun(guards), signed_in()],
            password_start(),
        );
        assert_eq!(got.steps, [Seen::Working, guard(ways), Seen::Done]);
        assert_eq!(got.hints, ["", hint]);
    }
    for guards in [&[(6, "")][..], &[(7, "")], &[(0, "")], &[(99, ""), (6, "")]] {
        let got = play(vec![key(), password_begun(guards)], password_start());
        let end = Seen::Failed(Note::UnsupportedGuard, 0);
        assert_eq!(got.steps, [Seen::Working, end]);
        assert_eq!(got.calls.len(), 2);
    }
}

#[test]
fn failures_while_beginning() {
    let cases = [
        (result(5), Note::BadPassword, 5),
        (result(27), Note::Expired, 27),
        (result(84), Note::Limited, 84),
        (result(87), Note::Limited, 87),
        (result(43), Note::Disabled, 43),
        (result(20), Note::ServiceDown, 20),
        (result(2), Note::Other, 2),
        (result(9), Note::Other, 9),
        (result(65), Note::Other, 65),
        (result(-1), Note::Other, -1),
        (Err(CallError::Http(500)), Note::ServiceDown, 500),
        (Err(CallError::Http(503)), Note::ServiceDown, 503),
        (Err(CallError::Http(429)), Note::Limited, 429),
        (Err(CallError::Http(403)), Note::Other, 403),
        (Err(CallError::Offline(12007)), Note::NoNetwork, 12007),
        (Err(CallError::Tls(12175)), Note::Tls, 12175),
        (Err(CallError::Malformed), Note::BadAnswer, 0),
        // Nothing useful inside, and not a message at all.
        (result(1), Note::BadAnswer, 0),
        (Ok((1, vec![0xFF])), Note::BadAnswer, 0),
    ];
    for (reply, note, code) in cases {
        let end = Seen::Failed(note, code);
        for (replies, start) in [
            (vec![reply.clone()], Start::Qr),
            (vec![reply.clone()], password_start()),
            (vec![key(), reply.clone()], password_start()),
        ] {
            // An empty answer to the password itself has a meaning of its own.
            if replies.len() == 2 && reply == result(1) {
                continue;
            }
            let calls = replies.len();
            let got = play(replies, start);
            assert_eq!(got.steps, [Seen::Working, end.clone()]);
            assert_eq!(got.calls.len(), calls, "a begin was repeated");
        }
    }
}

#[test]
fn a_password_answer_without_steam_id_means_a_wrong_password() {
    for reply in [
        result(1),
        Ok((1, message(|m| put_int(m, 1, 1)))),
        Ok((1, message(|m| put_bytes(m, 8, b"text")))),
    ] {
        let got = play(vec![key(), reply], password_start());
        assert_eq!(*got.end(), Seen::Failed(Note::BadPassword, 0));
        assert_eq!(got.calls.len(), 2);
    }
    // With a SteamID, but without what polling needs.
    let got = play(
        vec![key(), Ok((1, message(|m| put_int(m, 5, STEAM_ID))))],
        password_start(),
    );
    assert_eq!(*got.end(), Seen::Failed(Note::BadAnswer, 0));
}

#[test]
fn bad_keys_and_too_long_passwords_send_no_password() {
    let modulus = "c5".repeat(128);
    for reply in [
        key_with("", "010001"),
        key_with(&modulus, ""),
        key_with(&modulus, "01"),
        key_with(&modulus, "02"),
        key_with(&"c5".repeat(64), "010001"),
        key_with(&"c4".repeat(128), "010001"),
        key_with("no hex", "010001"),
    ] {
        let got = play(vec![reply], password_start());
        assert_eq!(*got.end(), Seen::Failed(Note::BadAnswer, 0));
        assert_eq!(got.methods(), [Method::PasswordKey]);
    }
    for (len, fits) in [(117, true), (118, false)] {
        let start = Start::Password {
            account: "someone".into(),
            password: Secret::from_vec(vec![b'x'; len]),
        };
        let got = play(vec![key(), password_begun(&[]), signed_in()], start);
        if fits {
            assert_eq!(*got.end(), Seen::Done);
        } else {
            assert_eq!(*got.end(), Seen::Failed(Note::BadPassword, 0));
            assert_eq!(got.methods(), [Method::PasswordKey]);
        }
    }
}

#[test]
fn qr_addresses_are_checked() {
    let longest = [QR_ADDRESS, &[b'1'; 200 - 17]].concat();
    assert_eq!(longest.len(), 200);
    let got = play(vec![qr_begun(&longest), signed_in()], Start::Qr);
    assert_eq!(*got.end(), Seen::Done);
    for bad in [
        &b""[..],
        b"http://s.team/q/1/1",
        b"https://s.team/x/1/1",
        b"https://s.team.example.com/q/1",
        b" https://s.team/q/1/1",
        b"https://s.team/q/1 1",
        b"https://s.team/q/1\n",
        b"https://s.team/q/\xC3\xA4",
        &[&longest[..], b"1"].concat(),
    ] {
        let end = Seen::Failed(Note::BadAnswer, 0);
        let got = play(vec![qr_begun(bad)], Start::Qr);
        assert_eq!(got.steps, [Seen::Working, end.clone()]);
        // The same for an address that arrives later. An empty one means "no change".
        if !bad.is_empty() {
            let later = Ok((1, message(|m| put_bytes(m, 2, bad))));
            let got = play(vec![qr_begun(URL), later], Start::Qr);
            assert_eq!(got.steps, [Seen::Working, qr(URL, false), end]);
        }
    }
}

#[test]
fn failures_while_polling() {
    for (reply, note, code) in [
        (result(9), Note::Declined, 9),
        (result(27), Note::Expired, 27),
        (result(84), Note::Limited, 84),
        (result(87), Note::Limited, 87),
        (result(43), Note::Disabled, 43),
        (result(5), Note::Other, 5),
        (result(20), Note::ServiceDown, 20),
        (Err(CallError::Http(429)), Note::Limited, 429),
        (Err(CallError::Http(404)), Note::Other, 404),
        (Err(CallError::Tls(12175)), Note::Tls, 12175),
        (Err(CallError::Malformed), Note::BadAnswer, 0),
        (Ok((1, vec![0xFF])), Note::BadAnswer, 0),
        // The token as a number.
        (Ok((1, message(|m| put_int(m, 3, 1)))), Note::BadAnswer, 0),
    ] {
        let got = play(vec![qr_begun(URL), result(1), reply], Start::Qr);
        assert_eq!(*got.end(), Seen::Failed(note, code));
        assert_eq!(got.calls.len(), 3);
    }
}

#[test]
fn five_failed_polls_in_a_row_are_repeated() {
    for (error, note, code) in [
        (CallError::Offline(12002), Note::NoNetwork, 12002),
        (CallError::Http(500), Note::ServiceDown, 500),
        (CallError::Http(599), Note::ServiceDown, 599),
    ] {
        // The good answer in between starts the count again.
        let mut replies = vec![qr_begun(URL)];
        replies.extend(vec![Err(error); 5]);
        replies.push(result(1));
        replies.extend(vec![Err(error); 5]);
        let mut good = replies.clone();
        good.push(signed_in());
        assert_eq!(*play(good, Start::Qr).end(), Seen::Done);

        replies.push(Err(error));
        let got = play(replies, Start::Qr);
        assert_eq!(*got.end(), Seen::Failed(note, code));
        assert_eq!(got.calls.len(), 1 + 5 + 1 + 6);
    }
}

#[test]
fn results_of_a_code() {
    let begin = || vec![key(), password_begun(&[(3, "")])];
    let ways = WAY_APP_CODE;
    for (reply, note, code) in [
        (result(27), Note::Expired, 27),
        (result(84), Note::Limited, 84),
        (result(87), Note::Limited, 87),
        (result(43), Note::Disabled, 43),
        (result(20), Note::ServiceDown, 20),
        (result(5), Note::Other, 5),
        (Err(CallError::Http(502)), Note::ServiceDown, 502),
        (Err(CallError::Http(429)), Note::Limited, 429),
        (Err(CallError::Offline(12007)), Note::NoNetwork, 12007),
        (Err(CallError::Tls(12175)), Note::Tls, 12175),
        (Err(CallError::Malformed), Note::BadAnswer, 0),
    ] {
        let got = play_codes([begin(), vec![reply]].concat(), CodeKind::App, &FAST);
        let end = Seen::Failed(note, code);
        assert_eq!(got.steps, [Seen::Working, guard(ways), end]);
        assert_eq!(got.sent(Method::Code).len(), 1);
    }
    for accepted in [1, 29] {
        let replies = [begin(), vec![result(accepted), signed_in()]].concat();
        let got = play_codes(replies, CodeKind::App, &FAST);
        let views = [Seen::Working, guard(ways), guard(ways), Seen::Done];
        assert_eq!(got.steps, views);
        let want = proto::code(1, STEAM_ID, CODE.as_bytes(), 3);
        assert_eq!(got.sent(Method::Code), [want.as_bytes()]);
    }
}

#[test]
fn wrong_codes_can_be_repeated_four_times() {
    for (kind, guard_type, ways, code) in [
        (CodeKind::Email, 2, WAY_EMAIL_CODE, 65),
        (CodeKind::App, 3, WAY_APP_CODE, 88),
    ] {
        let begin = vec![key(), password_begun(&[(guard_type, "")])];
        // The interval is long here, so there are only codes and no polls in between.
        let slow = Pace {
            min: Duration::from_secs(3600),
            max: Duration::from_secs(3600),
            limit: Duration::from_secs(60),
        };
        for wrong_ones in 1..=5 {
            let codes = vec![result(code); wrong_ones];
            let replies = [begin.clone(), codes, vec![result(1), signed_in()]].concat();
            let got = play_codes(replies, kind, &slow);

            let mut want = vec![Seen::Working, guard(ways)];
            if wrong_ones < 5 {
                want.extend(vec![wrong(ways, code); wrong_ones]);
                want.extend([guard(ways), Seen::Done]);
            } else {
                want.extend(vec![wrong(ways, code); 4]);
                want.push(Seen::Failed(Note::BadCode, code));
            }
            assert_eq!(got.steps, want);
            assert_eq!(got.sent(Method::Code).len(), (wrong_ones + 1).min(5));
            assert_eq!(got.sent(Method::PasswordBegin).len(), 1);
        }
    }
}

#[test]
fn a_code_that_was_not_asked_for_is_not_sent() {
    for (start, begin) in [
        (Start::Qr, vec![qr_begun(URL)]),
        (password_start(), vec![key(), password_begun(&[(2, "")])]),
        (password_start(), vec![key(), password_begun(&[(4, "")])]),
    ] {
        let (send, input) = channel();
        send.send(code(CodeKind::App)).unwrap();
        let replies = [begin, vec![result(1), signed_in()]].concat();
        let got = play_with(replies, start, &FAST, &mut |_| {}, &input, &mut |_| {});
        assert_eq!(*got.end(), Seen::Done);
        assert!(got.sent(Method::Code).is_empty());
    }
}

#[test]
fn a_new_client_id_is_used_for_all_later_calls() {
    let second = b"https://s.team/q/1/2";
    let rotated = message(|m| {
        put_int(m, 1, 2);
        put_bytes(m, 2, second);
    });
    let seen = Ok((1, message(|m| put_int(m, 5, 1))));
    let replies = vec![
        qr_begun(URL),
        seen,
        Ok((1, rotated)),
        result(1),
        // The number alone may change too.
        Ok((1, message(|m| put_int(m, 1, 3)))),
        signed_in(),
    ];
    let got = play(replies, Start::Qr);
    let want = [
        Seen::Working,
        qr(URL, false),
        qr(URL, true),
        // The new picture was not scanned yet.
        qr(second, false),
        Seen::Done,
    ];
    assert_eq!(got.steps, want);
    let polls: Vec<_> = got.sent(Method::Poll).iter().map(|m| m.to_vec()).collect();
    let want = [1, 1, 2, 2, 3].map(|id| proto::poll(id, REQUEST).as_bytes().to_vec());
    assert_eq!(polls, want);

    // Also for a code. An address without a QR code on the screen is ignored.
    let (send, input) = channel();
    let rotated = message(|m| {
        put_int(m, 1, 2);
        put_bytes(m, 2, second);
        put_int(m, 5, 1);
    });
    let mut asked = false;
    let mut react = |step: &Seen| {
        if matches!(step, Seen::Guard { seen: true, .. }) && !asked {
            asked = true;
            send.send(code(CodeKind::App)).unwrap();
        }
    };
    let begun = password_begun(&[(3, ""), (4, "")]);
    let replies = vec![key(), begun, Ok((1, rotated)), result(1), signed_in()];
    let start = password_start();
    let got = play_with(replies, start, &FAST, &mut |_| {}, &input, &mut react);
    // The code may meet a second poll in between, which then takes its answer. Both are fine:
    // the code goes to the new number whenever it is sent.
    for sent in got.sent(Method::Code) {
        assert_eq!(
            sent,
            proto::code(2, STEAM_ID, CODE.as_bytes(), 3).as_bytes()
        );
    }
    assert_eq!(got.sent(Method::Code).len(), 1);
    assert_eq!(*got.end(), Seen::Done);
}

#[test]
fn an_agreement_ends_the_attempt_in_any_answer() {
    let end = Seen::Failed(Note::Agreement, 0);
    for eresult in [1, 2, 5, 88] {
        let got = play(vec![key(), Ok((eresult, agreement(7)))], password_start());
        assert_eq!(*got.end(), end);
        let begin = vec![key(), password_begun(&[(3, "")])];
        let replies = [begin, vec![Ok((eresult, agreement(7)))]].concat();
        assert_eq!(*play_codes(replies, CodeKind::App, &FAST).end(), end);
        let replies = vec![qr_begun(URL), Ok((eresult, agreement(8)))];
        assert_eq!(*play(replies, Start::Qr).end(), end);
    }
    // Also together with a token.
    let (_, mut body) = signed_in().unwrap();
    body.extend(agreement(8));
    let got = play(vec![qr_begun(URL), Ok((1, body))], Start::Qr);
    assert_eq!(*got.end(), end);
}

#[test]
fn unsuitable_tokens_and_names_are_refused() {
    let good = token_for(STEAM_ID, FAR);
    let refused = Seen::Failed(Note::BadAnswer, 0);
    for reply in [
        signed_in_as(b"no token", b"someone"),
        signed_in_as(&token_for(7, FAR), b"someone"),
        signed_in_as(&token_for(STEAM_ID, 1), b"someone"),
        signed_in_as(&good, b""),
        signed_in_as(&good, b"a\0b"),
        signed_in_as(&good, &[b'a'; 65]),
        signed_in_as(&good, b"\xFF"),
    ] {
        let got = play(vec![qr_begun(URL), reply], Start::Qr);
        assert_eq!(*got.end(), refused);
    }
    // Another account is fine after a scan, and wrong after a password.
    let other = signed_in_as(&token_for(STEAM_ID + 1, FAR), b"someone");
    let got = play(vec![qr_begun(URL), other.clone()], Start::Qr);
    assert_eq!(*got.end(), Seen::Done);
    let replies = vec![key(), password_begun(&[]), other];
    assert_eq!(*play(replies, password_start()).end(), refused);
}

#[test]
fn the_whole_attempt_has_a_limit() {
    let pace = |max, limit| Pace {
        min: max,
        max,
        limit: Duration::from_millis(limit),
    };
    let expired = Seen::Failed(Note::Expired, 0);
    for pace in [
        pace(Duration::from_millis(1), 50),
        // The next poll would be far behind the limit.
        pace(Duration::from_secs(3600), 50),
    ] {
        let (_open, input) = channel();
        let start = Instant::now();
        let replies = vec![qr_begun(URL), result(1)];
        let got = play_with(replies, Start::Qr, &pace, &mut |_| {}, &input, &mut |_| {});
        assert_eq!(*got.end(), expired);
        assert!(start.elapsed() >= Duration::from_millis(50));
    }
}

#[test]
fn intervals_stay_inside_the_pace() {
    let (_open, input) = channel();
    let mut service = MockService::new("ok").unwrap();
    let ms = Duration::from_millis;
    let pace = Pace {
        min: ms(1_000),
        max: ms(30_000),
        limit: ms(600_000),
    };
    let attempt = Attempt {
        service: &mut service,
        inbox: Inbox {
            input: &input,
            code: None,
            cancelled: false,
        },
        pace: &pace,
        deadline: Instant::now(),
        view: match first_view() {
            Step::View(view) => view,
            _ => unreachable!(),
        },
        on: &mut |_| {},
    };
    for (seconds, want) in [
        (0.0, 5_000),
        (-1.0, 5_000),
        (f32::NAN, 5_000),
        (0.1, 1_000),
        (2.5, 2_500),
        (31.0, 30_000),
        (f32::MAX, 30_000),
        (f32::INFINITY, 30_000),
    ] {
        let pending = attempt.pending(1, REQUEST, seconds).ok().unwrap();
        assert_eq!(pending.interval, ms(want), "{seconds}");
    }
}

fn first_view() -> Step {
    let (_, input) = channel();
    let mut first = None;
    let mut service = MockService::new("offline").unwrap();
    run(&mut service, Start::Qr, &input, &FAST, &mut |step| {
        first.get_or_insert(step);
    });
    first.unwrap()
}

/// Cancels, or closes the channel, during call `at`.
fn cancel_during(replies: Vec<Reply>, start: Start, at: usize, close: bool) -> Outcome {
    let (send, input) = channel::<Input>();
    let send: RefCell<Option<Sender<Input>>> = RefCell::new(Some(send));
    let mut during = |n: usize| {
        if n == at {
            let send = send.take().unwrap();
            if !close {
                // The cancel counts, whatever else is waiting.
                send.send(code(CodeKind::App)).unwrap();
                send.send(Input::Cancel).unwrap();
            }
        }
    };
    play_with(replies, start, &FAST, &mut during, &input, &mut |_| {})
}

#[test]
fn nothing_happens_after_a_cancel() {
    let ends = |step: &Seen| matches!(step, Seen::Done | Seen::Failed(..));
    let qr = vec![qr_begun(URL), result(1), signed_in()];
    let password = vec![key(), password_begun(&[]), signed_in()];
    let failing = vec![qr_begun(URL), Err(CallError::Offline(1))];
    for close in [false, true] {
        for at in 1..=3 {
            for (replies, start) in [
                (&qr, Start::Qr),
                (&password, password_start()),
                (&failing, Start::Qr),
            ] {
                let got = cancel_during(replies.clone(), start, at, close);
                assert_eq!(got.calls.len(), at, "a call after the cancel");
                assert!(!got.steps.iter().any(ends), "a step after the cancel");
            }
        }
    }
}

#[test]
fn a_cancel_before_the_start_sends_nothing() {
    for start in [Start::Qr, password_start()] {
        let (send, input) = channel();
        send.send(Input::Cancel).unwrap();
        let got = play_with(
            vec![result(1)],
            start,
            &FAST,
            &mut |_| {},
            &input,
            &mut |_| {},
        );
        assert_eq!(got.steps, [Seen::Working]);
        assert!(got.calls.is_empty());
    }
}

#[test]
fn a_cancel_ends_the_waiting_at_once() {
    let slow = Pace {
        min: Duration::from_secs(3600),
        max: Duration::from_secs(3600),
        limit: Duration::from_secs(3600),
    };
    let (send, input) = channel();
    let mut react = |seen: &Seen| {
        if matches!(seen, Seen::Qr(..)) {
            let send = send.clone();
            // Late enough that the attempt is most likely waiting already.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                send.send(Input::Cancel).unwrap();
            });
        }
    };
    let replies = vec![qr_begun(URL)];
    let got = play_with(replies, Start::Qr, &slow, &mut |_| {}, &input, &mut react);
    assert_eq!(got.steps, [Seen::Working, qr(URL, false)]);
    assert_eq!(got.calls.len(), 1);
}

#[test]
fn random_answers_never_panic() {
    let mut random = Random(5);
    for _ in 0..3_000 {
        // Good answers with one changed byte, so that all stages are reached.
        let mut replies = if random.below(2) == 0 {
            vec![qr_begun(URL), result(1), signed_in()]
        } else {
            vec![key(), password_begun(&[(1, "x")]), signed_in()]
        };
        let start = if replies[0] == key() {
            password_start()
        } else {
            Start::Qr
        };
        let which = random.below(3);
        if let Ok((_, body)) = &mut replies[which] {
            if !body.is_empty() {
                let at = random.below(body.len());
                body[at] = random.below(256) as u8;
            }
        }
        // Some changes only lead to more waiting, so there must be an end.
        replies.push(result(9));
        let got = play(replies, start);
        assert!(matches!(got.end(), Seen::Done | Seen::Failed(..)));
    }
}

// ---- the mock service ----

/// Notes what goes to the mock service.
struct Recorder {
    inner: MockService,
    calls: Vec<(Method, Vec<u8>)>,
}

impl Service for Recorder {
    fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError> {
        self.calls.push((method, message.as_bytes().to_vec()));
        self.inner.call(method, message)
    }
}

/// Plays a scenario. Answers every question with a code, and cancels a QR code that nobody scans
/// after a few polls.
fn play_mock(name: &str, start: Start, patience: u32) -> Outcome {
    struct Impatient<'a> {
        inner: Recorder,
        polls_left: u32,
        send: &'a Sender<Input>,
    }
    impl Service for Impatient<'_> {
        fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError> {
            if method == Method::Poll {
                if self.polls_left == 0 {
                    self.send.send(Input::Cancel).unwrap();
                }
                self.polls_left = self.polls_left.saturating_sub(1);
            }
            self.inner.call(method, message)
        }
    }

    let (send, input) = channel();
    let mut service = Impatient {
        inner: Recorder {
            inner: MockService::new(name).unwrap(),
            calls: vec![],
        },
        polls_left: patience,
        send: &send,
    };
    let (mut steps, mut session, mut hints) = (vec![], None, vec![]);
    run(&mut service, start, &input, &FAST, &mut |step| {
        let seen = look(&step);
        steps.push(seen);
        match step {
            Step::View(view) => {
                for (way, kind) in [
                    (WAY_EMAIL_CODE, CodeKind::Email),
                    (WAY_APP_CODE, CodeKind::App),
                ] {
                    // Once, and again after a wrong one.
                    let asks = steps.len() == 2 || view.note == Note::BadCode;
                    if view.ways & way != 0 && asks {
                        send.send(code(kind)).unwrap();
                    }
                }
                hints.push(view.hint);
            }
            Step::Done(s) => session = Some(s),
            Step::Failed { .. } => {}
        }
    });
    Outcome {
        steps,
        calls: service.inner.calls,
        session,
        hints,
    }
}

const SCENARIOS: [&str; 12] = [
    "ok",
    "qr-rotate",
    "declined",
    "expired",
    "bad-password",
    "email",
    "app-and-phone",
    "wrong-once",
    "limited",
    "agreement",
    "garbage",
    "offline",
];

#[test]
fn every_scenario_with_a_qr_code() {
    let first = || qr(b"https://s.team/q/1/1001", false);
    let scanned = || qr(b"https://s.team/q/1/1001", true);
    let failed = Seen::Failed;
    for name in SCENARIOS {
        let want = match name {
            "ok" => vec![first(), scanned(), Seen::Done],
            "qr-rotate" => vec![
                first(),
                qr(b"https://s.team/q/1/1002", false),
                qr(b"https://s.team/q/1/1003", false),
                qr(b"https://s.team/q/1/1003", true),
                Seen::Done,
            ],
            "declined" => vec![first(), scanned(), failed(Note::Declined, 9)],
            "expired" => vec![first(), failed(Note::Expired, 27)],
            // Never scanned: the cancel ends it.
            "bad-password" | "email" | "app-and-phone" | "wrong-once" => vec![first()],
            "limited" => vec![failed(Note::Limited, 84)],
            "agreement" => vec![first(), failed(Note::Agreement, 0)],
            "garbage" => vec![failed(Note::BadAnswer, 0)],
            "offline" => vec![failed(Note::NoNetwork, 12007)],
            _ => unreachable!(),
        };
        let got = play_mock(name, Start::Qr, 8);
        assert_eq!(got.steps, [vec![Seen::Working], want].concat(), "{name}");
        if let Some(session) = got.session {
            assert!(crate::token::belongs_to(session.token_bytes(), STEAM_ID));
            assert_eq!(session.account_text(), "mock-user");
            assert!((199..=200).contains(&session.days_left(unix_now())));
        }
    }
}

#[test]
fn every_scenario_with_a_password() {
    let failed = Seen::Failed;
    let (app, phone) = (WAY_APP_CODE, WAY_PHONE);
    for name in SCENARIOS {
        let want = match name {
            "ok" | "qr-rotate" => vec![Seen::Done],
            "declined" => {
                let seen = Seen::Guard {
                    ways: phone,
                    note: Note::None,
                    code: 0,
                    seen: true,
                };
                vec![guard(phone), seen, failed(Note::Declined, 9)]
            }
            "expired" => vec![guard(phone), failed(Note::Expired, 27)],
            "bad-password" => vec![failed(Note::BadPassword, 5)],
            "email" => {
                let view = guard(WAY_EMAIL_CODE);
                vec![view.clone(), view, Seen::Done]
            }
            "app-and-phone" => vec![guard(app | phone), guard(app | phone), Seen::Done],
            "wrong-once" => vec![guard(app), wrong(app, 88), guard(app), Seen::Done],
            "limited" => vec![failed(Note::Limited, 84)],
            "agreement" => vec![failed(Note::Agreement, 0)],
            "garbage" => vec![failed(Note::BadAnswer, 0)],
            "offline" => vec![failed(Note::NoNetwork, 12007)],
            _ => unreachable!(),
        };
        let got = play_mock(name, password_start(), 8);
        assert_eq!(got.steps, [vec![Seen::Working], want].concat(), "{name}");
        if name == "email" {
            assert_eq!(got.hints[1], "example.com");
        }
        if let Some(session) = &got.session {
            assert_eq!(session.account_text(), "someone");
        }

        // The password goes out once at most, and never readable.
        assert!(got.sent(Method::PasswordKey).len() == 1, "{name}");
        let sent = got.sent(Method::PasswordBegin).len();
        assert_eq!(sent, usize::from(name != "garbage" && name != "offline"));
        let encoded = proto::base64(PASSWORD.as_bytes());
        for (_, message) in &got.calls {
            for text in [PASSWORD.as_bytes(), encoded.as_bytes()] {
                assert!(!message.windows(text.len()).any(|w| w == text), "{name}");
            }
        }
    }
}

#[test]
fn unknown_scenarios_are_refused() {
    for name in ["", "Ok", "ok ", "okay"] {
        assert!(MockService::new(name).is_none());
    }
}

#[test]
fn the_mock_notices_wrong_numbers() {
    let mut mock = MockService::new("app-and-phone").unwrap();
    let mut ask = |method, message: Secret| mock.call(method, &message).ok().unwrap().eresult;
    assert_eq!(ask(Method::QrBegin, proto::qr_begin()), 1);
    assert_eq!(ask(Method::Poll, proto::poll(1001, b"mock-request")), 1);
    assert_eq!(ask(Method::Poll, proto::poll(1002, b"mock-request")), 8);
    assert_eq!(ask(Method::Poll, proto::poll(1001, b"other")), 8);
    assert_eq!(ask(Method::Code, proto::code(1001, STEAM_ID, b"A", 3)), 1);
    assert_eq!(ask(Method::Code, proto::code(1002, STEAM_ID, b"A", 3)), 8);
    assert_eq!(ask(Method::Code, proto::code(1001, 7, b"A", 3)), 8);
    assert_eq!(ask(Method::Code, proto::code(1001, STEAM_ID, b"A", 2)), 88);
    let begin = proto::password_begin(b"a", b"QUI=", 1234);
    assert_eq!(ask(Method::PasswordBegin, begin), 8);
}

#[test]
fn revoke_sends_the_token_without_its_nul() {
    let session = MockService::session();
    let mut service = Script {
        replies: vec![result(8), Err(CallError::Offline(5))].into(),
        calls: vec![],
        during: &mut |_| {},
    };
    assert_eq!(revoke(&mut service, &session), Ok(8));
    assert_eq!(revoke(&mut service, &session), Err(CallError::Offline(5)));
    let want = proto::revoke(session.token_bytes());
    assert!(!want.as_bytes().contains(&0));
    for (method, message) in &service.calls {
        assert_eq!(*method, Method::Revoke);
        assert!(message == want.as_bytes());
    }
}
