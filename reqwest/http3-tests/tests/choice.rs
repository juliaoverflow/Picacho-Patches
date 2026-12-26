//! Patch 0005: which requests go over HTTP/3 where the client's owner chooses,
//! and which go over TCP instead.
mod common;
use common::*;
use http::Version;
use reqwest::blocking::Body;
use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

#[test]
fn tcp_first_then_http3_once_heard_and_connected() {
    let s = server(Udp::Good);
    let (c, told) = client(&[&s], &[], 0);
    assert_eq!(get(&c, &s), "tcp");
    assert_eq!(get(&c, &s), "tcp");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(get(&c, &s), "udp");
    assert_eq!(get(&c, &s), "udp");
    assert_eq!(s.conns.load(SeqCst), 1);
    assert_eq!(*told.told.lock().unwrap(), ["connected"]);
}

#[test]
fn waiting_gets_the_first_request_over_http3() {
    let s = server(Udp::Good);
    let (c, _) = client(&[&s], &[&s], 2000);
    assert_eq!(get(&c, &s), "udp");
    assert_eq!(counts(&s), (0, 1));
}

#[test]
fn no_udp_costs_at_most_the_wait() {
    for k in [Udp::None, Udp::Silent] {
        let s = server(k.clone());
        let (c, told) = client(&[&s], &[&s], 300);
        let t = Instant::now();
        let r = c
            .post(url(&s))
            .body(Body::new(std::io::Cursor::new("payload")))
            .send()
            .unwrap();
        assert_eq!(r.text().unwrap(), "tcp");
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        std::thread::sleep(Duration::from_secs(11));
        assert_eq!(*told.told.lock().unwrap(), ["failed"]);
    }
}

#[test]
fn an_untrusted_http3_server_gets_nothing() {
    let (s, o) = (server(Udp::Good), server(Udp::Good));
    let (c, told) = client(&[&o], &[&s], 1000);
    assert_eq!(get(&c, &s), "tcp");
    assert_eq!(counts(&s), (1, 0));
    assert_eq!(*told.told.lock().unwrap(), ["failed"]);
}

#[test]
fn a_closing_connections_streamed_request_goes_on() {
    let s = server(Udp::GoAway);
    let (c, _) = client(&[&s], &[&s], 1000);
    assert_eq!(get(&c, &s), "udp");
    std::thread::sleep(Duration::from_millis(200));
    let r = c
        .post(url(&s))
        .body(Body::new(std::io::Cursor::new("payload")))
        .send()
        .unwrap();
    assert_eq!(r.text().unwrap(), "tcp");
    assert_eq!(counts(&s), (1, 1));
    assert_eq!(get(&c, &s), "udp");
}

#[test]
fn a_sent_request_isnt_sent_over_tcp() {
    let s = server(Udp::DropFirst);
    let (c, _) = client(&[&s], &[&s], 1000);
    assert!(c.post(url(&s)).body("payload").send().is_err());
    assert_eq!(counts(&s), (0, 1));
    assert_eq!(get(&c, &s), "udp");
}

#[test]
fn a_rejected_one_is_sent_again() {
    let s = server(Udp::RejectFirst);
    let (c, _) = client(&[&s], &[&s], 1000);
    assert!(c.post(url(&s)).body("payload").send().is_ok());
    assert_eq!(counts(&s), (0, 2));
}

#[test]
fn redirects_choose_again() {
    let plain = server(Udp::None);
    let s = server(Udp::Redirect(url(&plain)));
    let (c, _) = client(&[&s], &[&s], 1000);
    let r = c.get(url(&s)).send().unwrap();
    assert_eq!(r.text().unwrap(), "tcp");
    assert_eq!((counts(&s), counts(&plain)), ((0, 1), (1, 0)));
}

#[test]
fn a_version_asked_for_is_kept() {
    let s = server(Udp::Good);
    let (c, _) = client(&[&s], &[&s], 1000);
    let _ = c.get(url(&s)).version(Version::HTTP_2).send();
    assert_eq!(s.udp.load(SeqCst), 0);
}

#[test]
fn slow_answers_live_and_idle_connections_dont() {
    let s = server(Udp::Slow(26));
    let (c, _) = client(&[&s], &[&s], 1000);
    let r = c
        .get(url(&s))
        .timeout(Duration::from_secs(60))
        .send()
        .unwrap();
    assert_eq!(r.text().unwrap(), "udp");
    let q = s.open.lock().unwrap()[0].clone();
    std::thread::sleep(Duration::from_secs(5));
    assert!(q.close_reason().is_none());
    std::thread::sleep(Duration::from_secs(45));
    let why = q.close_reason();
    assert!(
        why.is_some() && why != Some(quinn::ConnectionError::TimedOut),
        "{why:?}"
    );
}

#[test]
fn a_closing_connections_answers_still_come() {
    let s = server(Udp::Trickle);
    let (c, _) = client(&[&s], &[&s], 1000);
    let first = c.get(url(&s)).send().unwrap();
    assert_eq!(first.version(), Version::HTTP_3);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(get(&c, &s), "tcp");
    assert_eq!(get(&c, &s), "udp");
    assert_eq!(first.text().unwrap(), "udp");
}

/// h3-quinn before 0.0.12 could lose what was still buffered when a body ended.
#[test]
fn bodies_arrive_whole() {
    for size in [1usize, 1199, 65_536, 1_048_577] {
        let s = server(Udp::Good);
        let (c, _) = client(&[&s], &[&s], 2000);
        for _ in 0..20 {
            let r = c
                .post(url(&s))
                .body(Body::new(std::io::Cursor::new(vec![7u8; size])))
                .send()
                .unwrap();
            assert_eq!(r.version(), Version::HTTP_3);
        }
        assert_eq!(s.bytes.load(SeqCst), size * 20, "{size}");
    }
}
