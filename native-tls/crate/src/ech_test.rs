// Picacho patch 0003, against `openssl s_server` (OpenSSL 4.0 or later on the
// PATH): Encrypted ClientHello taken, refused and turned off, and the
// tls-exporter binding against the server's own export.
use super::*;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

const PUBLIC: &str = "public.example.test";
const SECRET: &str = "secret.example.test";

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("openssl on the PATH");
    assert!(
        out.status.success(),
        "openssl {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A certificate authority, and certificates of its for the public and the
/// secret name.
struct Pki {
    dir: tempfile::TempDir,
}

impl Pki {
    fn new() -> Pki {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let key = [
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
        ];
        for (ca, name) in [("ca", "Test CA"), ("other", "Other CA")] {
            openssl(
                d,
                &[
                    &["req", "-x509"],
                    &key[..],
                    &[
                        "-keyout",
                        &format!("{ca}.key"),
                        "-out",
                        &format!("{ca}.pem"),
                    ],
                    &["-subj", &format!("/CN={name}"), "-days", "30"],
                    &["-addext", "basicConstraints=critical,CA:TRUE"],
                ]
                .concat(),
            );
        }
        for (file, names, ca) in [
            ("public", format!("DNS:{PUBLIC}"), "ca"),
            ("secret", format!("DNS:{SECRET}"), "ca"),
            ("stranger", format!("DNS:{PUBLIC}"), "other"),
        ] {
            openssl(
                d,
                &[
                    &["req"],
                    &key[..],
                    &[
                        "-keyout",
                        &format!("{file}.key"),
                        "-out",
                        &format!("{file}.csr"),
                    ],
                    &["-subj", &format!("/CN={file}")],
                ]
                .concat(),
            );
            fs::write(d.join("ext"), format!("subjectAltName={names}\n")).unwrap();
            openssl(
                d,
                &[
                    "x509",
                    "-req",
                    "-in",
                    &format!("{file}.csr"),
                    "-CA",
                    &format!("{ca}.pem"),
                    "-CAkey",
                    &format!("{ca}.key"),
                    "-CAcreateserial",
                    "-days",
                    "30",
                    "-extfile",
                    "ext",
                    "-out",
                    &format!("{file}.pem"),
                ],
            );
        }
        Pki { dir }
    }
    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }
    /// A new ECH key for `public_name` in `file`, and its ECHConfigList.
    fn ech_key(&self, file: &str, public_name: &str) -> Vec<u8> {
        openssl(
            self.dir.path(),
            &["ech", "-public_name", public_name, "-out", file],
        );
        let pem = fs::read_to_string(self.path(file)).unwrap();
        let config = pem.split("-----BEGIN ECHCONFIG-----").nth(1).unwrap();
        let b64: String = config
            .split("-----END")
            .next()
            .unwrap()
            .split_whitespace()
            .collect();
        openssl::base64::decode_block(&b64).unwrap()
    }
    fn connector(&self, choose: EncryptedHello) -> TlsConnectorBuilder {
        let mut builder = TlsConnector::builder();
        let ca = fs::read(self.path("ca.pem")).unwrap();
        builder
            .add_root_certificate(Certificate::from_pem(&ca).unwrap())
            .encrypted_hello(move |domain| {
                assert_eq!(domain, SECRET);
                choose.clone()
            });
        builder
    }
}

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// `s_server` showing `cert`, and the secret name's certificate to those
    /// who ask for it, with `more` arguments.
    fn start(pki: &Pki, cert: &str, more: &[&str]) -> Server {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut child = Command::new("openssl")
            .args(["s_server", "-accept", &format!("127.0.0.1:{port}"), "-www"])
            .args([
                "-cert",
                &format!("{cert}.pem"),
                "-key",
                &format!("{cert}.key"),
            ])
            .args([
                "-cert2",
                "secret.pem",
                "-key2",
                "secret.key",
                "-servername",
                SECRET,
            ])
            .args(more)
            .current_dir(pki.dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // It says ACCEPT once it listens.
        let mut out = child.stdout.take().unwrap();
        let mut seen = Vec::new();
        let mut byte = [0];
        while !seen.ends_with(b"ACCEPT") {
            assert_eq!(out.read(&mut byte).unwrap(), 1, "s_server ended");
            seen.push(byte[0]);
        }
        std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
        Server { child, port }
    }
    /// The handshake's outcome, and everything the client sent.
    fn connect(&self, tls: &TlsConnector) -> (result::Result<TlsStream<Tap>, Error>, Vec<u8>) {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let outcome = tls
            .connect(SECRET, Tap(stream, sent.clone()))
            .map_err(|e| match e {
                HandshakeError::Failure(e) => e,
                HandshakeError::WouldBlock(_) => panic!("blocking stream"),
            });
        let sent = sent.lock().unwrap().clone();
        (outcome, sent)
    }
}

/// A stream that keeps what is written to it.
#[derive(Debug)]
struct Tap(TcpStream, Arc<Mutex<Vec<u8>>>);
impl Read for Tap {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl Write for Tap {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.0.write(buf)?;
        self.1.lock().unwrap().extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn says(sent: &[u8], name: &str) -> bool {
    sent.windows(name.len()).any(|w| w == name.as_bytes())
}

#[test]
fn ech_is_taken_and_hides_the_name() {
    let pki = Pki::new();
    let configs = pki.ech_key("ech.pem", PUBLIC);
    assert!(ech_supported() && ech_usable(&configs) && ech_well_formed(&configs));
    let server = Server::start(&pki, "public", &["-ech_key", "ech.pem"]);

    let tls = pki
        .connector(EncryptedHello::Configs(configs.clone()))
        .build()
        .unwrap();
    let (stream, sent) = server.connect(&tls);
    assert!(stream.unwrap().ech_accepted());
    assert!(says(&sent, PUBLIC) && !says(&sent, SECRET));

    // One that doesn't verify says so as well, and a configuration it can't
    // use before the good one is passed over.
    let mut list = vec![0xfe, 0x0c, 0, 1, 0];
    list.extend(&configs[2..]);
    let list = [&(list.len() as u16).to_be_bytes()[..], &list].concat();
    let tls = pki
        .connector(EncryptedHello::Configs(list))
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let (stream, sent) = server.connect(&tls);
    assert!(stream.unwrap().ech_accepted() && !says(&sent, SECRET));

    for plain in [EncryptedHello::Off, EncryptedHello::Grease] {
        let tls = pki.connector(plain.clone()).build().unwrap();
        let (stream, sent) = server.connect(&tls);
        assert!(!stream.unwrap().ech_accepted() && says(&sent, SECRET));
        let extension = sent.windows(2).any(|w| w == [0xfe, 0x0d]);
        assert!(extension || plain == EncryptedHello::Off);
    }
}

#[test]
fn ech_without_a_usable_configuration_is_only_greased() {
    let pki = Pki::new();
    let server = Server::start(&pki, "public", &[]);
    let configs = vec![0, 5, 0xfe, 0x0c, 0, 1, 0];
    assert!(ech_well_formed(&configs) && !ech_usable(&configs));
    let tls = pki
        .connector(EncryptedHello::Configs(configs))
        .build()
        .unwrap();
    assert!(!server.connect(&tls).0.unwrap().ech_accepted());
}

#[test]
fn ech_rejected_gives_the_servers_configurations() {
    let pki = Pki::new();
    let old = pki.ech_key("old.pem", PUBLIC);
    let new = pki.ech_key("new.pem", PUBLIC);
    let server = Server::start(&pki, "public", &["-ech_key", "new.pem"]);

    let tls = pki
        .connector(EncryptedHello::Configs(old.clone()))
        .build()
        .unwrap();
    let (stream, sent) = server.connect(&tls);
    let rejection = stream.unwrap_err().ech_rejection().unwrap();
    assert_eq!(rejection.public_name(), PUBLIC);
    assert_eq!(rejection.retry_configs(), Some(&new[..]));
    assert!(!says(&sent, SECRET));

    let retry = rejection.retry_configs().unwrap().to_vec();
    let tls = pki
        .connector(EncryptedHello::Configs(retry))
        .build()
        .unwrap();
    assert!(server.connect(&tls).0.unwrap().ech_accepted());

    // A connector that verifies nothing still fails, and vouches for nothing.
    let tls = pki
        .connector(EncryptedHello::Configs(old))
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()
        .unwrap();
    let (stream, sent) = server.connect(&tls);
    assert!(stream.unwrap_err().ech_rejection().is_none());
    assert!(!says(&sent, SECRET));
}

#[test]
fn ech_rejected_without_configurations_says_so() {
    let pki = Pki::new();
    let configs = pki.ech_key("ech.pem", PUBLIC);
    let server = Server::start(&pki, "public", &[]);
    let tls = pki
        .connector(EncryptedHello::Configs(configs))
        .build()
        .unwrap();
    let (stream, sent) = server.connect(&tls);
    let rejection = stream.unwrap_err().ech_rejection().unwrap();
    assert_eq!(rejection.retry_configs(), None);
    assert!(!says(&sent, SECRET));
}

#[test]
fn ech_rejections_count_only_from_the_public_name() {
    let pki = Pki::new();
    let old = pki.ech_key("old.pem", PUBLIC);
    let elsewhere = pki.ech_key("elsewhere.pem", "elsewhere.example.test");
    pki.ech_key("new.pem", PUBLIC);
    // Another authority's certificate, and one for another name.
    for (cert, configs) in [("stranger", &old), ("public", &elsewhere)] {
        for key in [&["-ech_key", "new.pem"][..], &[]] {
            let server = Server::start(&pki, cert, key);
            let tls = pki
                .connector(EncryptedHello::Configs(configs.clone()))
                .build()
                .unwrap();
            let (stream, sent) = server.connect(&tls);
            assert!(stream.unwrap_err().ech_rejection().is_none());
            assert!(!says(&sent, SECRET));
        }
    }
    // TLS 1.2 alone: the inner ClientHello may not offer it (section 6.1),
    // so the handshake fails without a word about ECH.
    let server = Server::start(&pki, "public", &["-tls1_2"]);
    let tls = pki.connector(EncryptedHello::Configs(old)).build().unwrap();
    let (stream, sent) = server.connect(&tls);
    assert!(stream.unwrap_err().ech_rejection().is_none());
    assert!(!says(&sent, SECRET));
}

#[test]
fn ech_rejections_never_get_the_client_certificate() {
    let pki = Pki::new();
    let configs = pki.ech_key("ech.pem", PUBLIC);
    let read = |file| fs::read(pki.path(file)).unwrap();
    let identity = Identity::from_pkcs8(&read("secret.pem"), &read("secret.key")).unwrap();
    // The server asks for one, and says which it got (`-www` answers after a
    // finished handshake only, so a rejected connection's log has none).
    let log = pki.path("log");
    for (key, taken) in [(&["-ech_key", "ech.pem"][..], true), (&[], false)] {
        let args = [
            &[
                "-verify",
                "1",
                "-msg",
                "-msgfile",
                log.to_str().unwrap(),
                "-naccept",
                "1",
            ][..],
            key,
        ]
        .concat();
        let mut server = Server::start(&pki, "public", &args);
        let tls = pki
            .connector(EncryptedHello::Configs(configs.clone()))
            .identity(identity.clone())
            .build()
            .unwrap();
        let (stream, _) = server.connect(&tls);
        assert_eq!(stream.is_ok(), taken);
        if let Ok(mut stream) = stream {
            stream.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        }
        server.child.wait().unwrap();
        let log = fs::read_to_string(&log).unwrap();
        let certificates = log
            .lines()
            .filter(|l| l.starts_with("<<<") && l.ends_with("Certificate"))
            .count();
        assert_eq!(certificates, usize::from(taken), "{log}");
    }
}

#[test]
fn tls_exporter_is_the_servers_and_tls_1_3s_only() {
    let pki = Pki::new();
    for (version, defined) in [("-tls1_3", true), ("-tls1_2", false)] {
        // `s_server` prints what it exports once the handshake is done.
        let mut child = Command::new("openssl")
            .args([
                "s_server",
                "-accept",
                "127.0.0.1:0",
                "-naccept",
                "1",
                version,
            ])
            .args(["-cert", "secret.pem", "-key", "secret.key"])
            .args([
                "-keymatexport",
                "EXPORTER-Channel-Binding",
                "-keymatexportlen",
                "32",
            ])
            .current_dir(pki.dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut out = io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.starts_with("ACCEPT ") {
            line.clear();
            assert!(io::BufRead::read_line(&mut out, &mut line).unwrap() > 0);
        }
        let address = line.trim().trim_start_matches("ACCEPT ").to_owned();
        let tls = pki.connector(EncryptedHello::Off).build().unwrap();
        let stream = TcpStream::connect(address).unwrap();
        let mut stream = tls.connect(SECRET, stream).unwrap();
        let ours = stream.tls_exporter().unwrap();
        stream.write_all(b"x\n").unwrap();
        stream.shutdown().unwrap();
        drop(stream);
        let mut said = String::new();
        out.read_to_string(&mut said).unwrap();
        child.wait().unwrap();
        let theirs = said
            .lines()
            .find_map(|l| l.trim().strip_prefix("Keying material: "))
            .expect("exported keying material");
        assert_eq!(ours.is_some(), defined);
        if let Some(ours) = ours {
            let ours: String = ours.iter().map(|b| format!("{b:02X}")).collect();
            assert_eq!((ours.len(), ours.as_str()), (64, theirs));
        }
    }
}
