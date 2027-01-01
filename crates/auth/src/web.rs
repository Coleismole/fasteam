//! The real service, over HTTPS.

use hushwisp_ipc::Secret;
use hushwisp_net::{Client, NetError, Reply, Site};

use crate::{proto, Answer, CallError, Method, Service};

const MAX_REPLY: usize = 64 * 1024;
const FIELD: &[u8] = b"input_protobuf_encoded=";

pub struct WebService {
    client: Client,
}

impl WebService {
    /// Contacts nobody yet.
    pub fn new() -> Result<Self, CallError> {
        let client = Client::new(Site::Api).map_err(call_error)?;
        Ok(WebService { client })
    }
}

impl Service for WebService {
    fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError> {
        let path = path(method);
        let form = form(message);
        let reply = if method == Method::PasswordKey {
            // This path holds the account name, so it is a secret too.
            let mut query = Secret::with_capacity(path.len() + 1 + form.as_bytes().len());
            query.push(path.as_bytes());
            query.push(b"?");
            query.push(form.as_bytes());
            self.client.get(&query, MAX_REPLY)
        } else {
            self.client.post_form(path, &form, MAX_REPLY)
        };
        reply.map_err(call_error).and_then(answer)
    }
}

fn path(method: Method) -> &'static str {
    match method {
        Method::QrBegin => "/IAuthenticationService/BeginAuthSessionViaQR/v1/",
        Method::PasswordKey => "/IAuthenticationService/GetPasswordRSAPublicKey/v1/",
        Method::PasswordBegin => "/IAuthenticationService/BeginAuthSessionViaCredentials/v1/",
        Method::Code => "/IAuthenticationService/UpdateAuthSessionWithSteamGuardCode/v1/",
        Method::Poll => "/IAuthenticationService/PollAuthSessionStatus/v1/",
        Method::Revoke => "/IAuthenticationService/RevokeToken/v1/",
    }
}

/// The message in base64, with the characters escaped that mean something else in a form.
fn form(message: &Secret) -> Secret {
    let text = proto::base64(message.as_bytes());
    let mut out = Secret::with_capacity(FIELD.len() + text.as_bytes().len() * 2);
    out.push(FIELD);
    for c in text.as_bytes() {
        match c {
            b'+' => out.push(b"%2B"),
            b'/' => out.push(b"%2F"),
            b'=' => out.push(b"%3D"),
            c => out.push(&[*c]),
        }
    }
    out
}

fn answer(reply: Reply) -> Result<Answer, CallError> {
    if reply.status != 200 {
        return Err(CallError::Http(reply.status));
    }
    Ok(Answer {
        eresult: reply.eresult.ok_or(CallError::Malformed)?,
        body: reply.body,
    })
}

fn call_error(e: NetError) -> CallError {
    match e {
        NetError::Os(code) => CallError::Offline(code),
        NetError::Tls(code) => CallError::Tls(code),
        NetError::TooBig | NetError::BadPath => CallError::Malformed,
    }
}

#[cfg(test)]
mod tests {
    //! No request is sent here.

    use super::*;

    #[test]
    fn the_form_is_escaped() {
        let message = Secret::from_vec(vec![0xFB, 0xFF, 0xFE, 0xFF]);
        let want = b"input_protobuf_encoded=%2B%2F%2F%2B%2Fw%3D%3D";
        assert_eq!(form(&message).as_bytes(), want);
    }

    #[test]
    fn status_and_result_decide_about_the_answer() {
        let reply = |status, eresult| Reply {
            status,
            eresult,
            body: Secret::from_vec(vec![1, 2]),
        };
        let good = answer(reply(200, Some(88))).ok().unwrap();
        assert_eq!((good.eresult, good.body.as_bytes()), (88, &[1u8, 2][..]));
        for (status, eresult, want) in [
            (200, None, CallError::Malformed),
            (429, Some(1), CallError::Http(429)),
            (503, None, CallError::Http(503)),
            (302, Some(1), CallError::Http(302)),
        ] {
            assert_eq!(answer(reply(status, eresult)).err(), Some(want));
        }
    }

    #[test]
    fn network_errors_keep_their_number() {
        for (error, want) in [
            (NetError::Os(12007), CallError::Offline(12007)),
            (NetError::Tls(12175), CallError::Tls(12175)),
            (NetError::TooBig, CallError::Malformed),
            (NetError::BadPath, CallError::Malformed),
        ] {
            assert_eq!(call_error(error), want);
        }
    }
}
