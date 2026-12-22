//! `FcmClient::register` against a loopback HTTPS server standing in for
//! Google's hosts: what is sent, and how the answers are read.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use fcm_receiver_rs::client::{AndroidApp, FcmClient};
use fcm_receiver_rs::http_client::build_endpoint_url;
use fcm_receiver_rs::proto::{ProtoEncoder, WireType};
use fcm_receiver_rs::Error;
use openssl::asn1::Asn1Time;
use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::rsa::Rsa;
use openssl::x509::{X509NameBuilder, X509};

const ANDROID_ID: u64 = 0x3a5c_0123_4567_89ab;
const SECURITY_TOKEN: u64 = 0xfedc_ba98_7654_3210;
const HOSTS: [&str; 3] = [
    "android.clients.google.com",
    "firebaseinstallations.googleapis.com",
    "fcmregistrations.googleapis.com",
];

struct Request {
    line: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    fn form(&self) -> HashMap<String, String> {
        url::form_urlencoded::parse(&self.body).into_owned().collect()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

fn identity() -> native_tls::Identity {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "loopback").unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(2).unwrap()).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    native_tls::Identity::from_pkcs8(
        &cert.build().to_pem().unwrap(),
        &key.private_key_to_pem_pkcs8().unwrap(),
    )
    .unwrap()
}

/// Answers one request per connection with `answers` in turn, and hands on
/// what was asked.
fn serve(answers: Vec<(&'static str, Vec<u8>)>) -> (reqwest::blocking::Client, mpsc::Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let acceptor = native_tls::TlsAcceptor::new(identity()).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (status, answer) in answers {
            let (stream, _) = listener.accept().unwrap();
            let mut stream = BufReader::new(acceptor.accept(stream).unwrap());
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            let mut headers = HashMap::new();
            loop {
                let mut header = String::new();
                stream.read_line(&mut header).unwrap();
                let Some((name, value)) = header.trim_end().split_once(':') else {
                    break;
                };
                headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
            }
            let mut body = vec![0; headers["content-length"].parse().unwrap()];
            stream.read_exact(&mut body).unwrap();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                answer.len()
            );
            let stream = stream.get_mut();
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&answer).unwrap();
            stream.flush().unwrap();
            let _ = stream.shutdown();
            let line = line.trim_end().to_owned();
            let _ = tx.send(Request { line, headers, body });
        }
    });
    let mut client = reqwest::blocking::Client::builder()
        .tls_backend_native()
        .http1_only()
        .no_proxy()
        .tls_danger_accept_invalid_certs(true);
    for host in HOSTS {
        client = client.resolve(host, address);
    }
    (client.build().unwrap(), rx)
}

fn check_in_answer() -> Vec<u8> {
    let mut out = ProtoEncoder::new();
    out.encode_bool(1, true);
    out.encode_int64(3, 1_790_000_000_000);
    out.encode_fixed64(7, ANDROID_ID);
    out.encode_fixed64(8, SECURITY_TOKEN);
    // A field this crate doesn't know.
    out.encode_field_number(11, WireType::LengthDelimited);
    out.encode_varint_value(2);
    let mut out = out.into_bytes();
    out.extend_from_slice(b"ok");
    out
}

fn client(http: reqwest::blocking::Client) -> FcmClient {
    let mut client = FcmClient::with_http_client(
        "api-key".into(),
        "1:1234:web:abcd".into(),
        "project".into(),
        http,
    );
    client.create_new_keys().unwrap();
    client
}

fn login() -> String {
    format!("AidLogin {ANDROID_ID}:{SECURITY_TOKEN}")
}

#[test]
fn android_tokens_are_registered_against_the_installation() {
    let (http, asked) = serve(vec![
        ("200 OK", check_in_answer()),
        (
            "200 OK",
            br#"{"name":"projects/1234/installations/given","fid":"given-installation-id0","refreshToken":"r","authToken":{"token":"install-auth","expiresIn":"604800s"}}"#.to_vec(),
        ),
        ("200 OK", b"token=given-installation-id0:APA91b_token".to_vec()),
    ]);
    let mut client = client(http);
    client.android_app = Some(AndroidApp {
        gcm_sender_id: "1234".into(),
        android_package: "com.example.mail".into(),
        android_package_cert: "AB12".into(),
    });
    let (fcm, gcm, android_id, security_token) = client.register().unwrap();
    assert_eq!(fcm, "given-installation-id0:APA91b_token");
    assert_eq!(gcm, "");
    assert_eq!((android_id, security_token), (ANDROID_ID, SECURITY_TOKEN));

    let check_in = asked.recv().unwrap();
    assert_eq!(check_in.line, "POST /checkin HTTP/1.1");
    assert_eq!(check_in.headers["content-type"], "application/x-protobuf");
    assert!(!check_in.body.is_empty());

    let install = asked.recv().unwrap();
    assert_eq!(install.line, "POST /v1/projects/project/installations HTTP/1.1");
    assert_eq!(install.headers["x-goog-api-key"], "api-key");
    assert_eq!(install.headers["x-android-package"], "com.example.mail");
    assert_eq!(install.headers["x-android-cert"], "AB12");
    let body = install.json();
    assert_eq!(body["appId"], "1:1234:web:abcd");
    assert_eq!(body["sdkVersion"], "a:17.0.0");
    let fid = body["fid"].as_str().unwrap();
    assert_eq!(fid.len(), 22);
    assert!(matches!(fid.as_bytes()[0], b'c'..=b'f'), "a Firebase installation id: {fid}");

    let register = asked.recv().unwrap();
    assert_eq!(register.line, "POST /c2dm/register3 HTTP/1.1");
    assert_eq!(register.headers["authorization"], login());
    let form = register.form();
    assert_eq!(form["X-appid"], "given-installation-id0");
    assert_eq!(form["X-Goog-Firebase-Installations-Auth"], "install-auth");
    assert_eq!(form["app"], "com.example.mail");
    assert_eq!(form["cert"], "AB12");
    assert_eq!(form["sender"], "1234");
    assert_eq!(form["X-subtype"], "1234");
    assert_eq!(form["device"], ANDROID_ID.to_string());
}

#[test]
fn web_push_tokens_carry_the_keys() {
    let (http, asked) = serve(vec![
        ("200 OK", check_in_answer()),
        ("200 OK", b"token=gcm-token".to_vec()),
        ("200 OK", br#"{"authToken":{"token":"install-auth"}}"#.to_vec()),
        (
            "200 OK",
            br#"{"name":"projects/1234/registrations/x","token":"fcm-token","web":{}}"#.to_vec(),
        ),
    ]);
    let mut client = client(http);
    client.vapid_key = "vapid".into();
    let (fcm, gcm, ..) = client.register().unwrap();
    assert_eq!((fcm.as_str(), gcm.as_str()), ("fcm-token", "gcm-token"));

    asked.recv().unwrap();
    let register = asked.recv().unwrap();
    assert_eq!(register.headers["authorization"], login());
    let form = register.form();
    assert_eq!(form["app"], "org.chromium.linux");
    assert!(!form.contains_key("X-appid"));
    assert_eq!(asked.recv().unwrap().json()["sdkVersion"], "w:0.6.4");
    let web = asked.recv().unwrap();
    assert_eq!(web.line, "POST /v1/projects/project/registrations HTTP/1.1");
    assert_eq!(web.headers["x-goog-firebase-installations-auth"], "install-auth");
    let web = web.json();
    assert_eq!(web["web"]["applicationPubKey"], "vapid");
    assert_eq!(web["web"]["endpoint"], build_endpoint_url("gcm-token"));
    // An uncompressed P-256 point and 16 bytes, base64url without padding.
    assert_eq!(web["web"]["p256dh"].as_str().unwrap().len(), 87);
    assert_eq!(web["web"]["auth"].as_str().unwrap().len(), 22);
}

#[test]
fn refusals_are_errors() {
    let refused = |answers| {
        let (http, _asked) = serve(answers);
        let mut client = client(http);
        client.register().unwrap_err()
    };
    let e = refused(vec![
        ("200 OK", check_in_answer()),
        ("200 OK", b"Error=PHONE_REGISTRATION_ERROR".to_vec()),
    ]);
    assert!(matches!(&e, Error::Other(m) if m == "PHONE_REGISTRATION_ERROR"), "{e}");
    let e = refused(vec![("503 Service Unavailable", b"later".to_vec())]);
    assert!(e.to_string().contains("503"), "{e}");
    // The connection breaks off: a network error, which callers retry.
    let e = refused(vec![]);
    assert!(matches!(e, Error::Http(_)), "{e}");
}
