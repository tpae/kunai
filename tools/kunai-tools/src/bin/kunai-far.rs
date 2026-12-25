//! A TCP proxy that makes a server on this machine as slow to reach as one
//! that is far away (scripts/net-bench.sh).
//!
//!   kunai-far <listen address> <target address> <round trip in ms>
//!
//! Every byte arrives half a round trip after it was sent. The first ones of a
//! connection arrive a whole round trip later than that, as they would after
//! TCP's handshake. One direction of a connection carries at most 4 MiB in a
//! round trip, which is about what Linux allows by itself. There is no other
//! limit: no slow start, no loss, no TLS handshake. What is measured
//! through it is better than the real thing at the same distance.

use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Bytes on their way in one direction of one connection: half of what a
/// round trip may carry, as they are on their way for half a round trip.
const WINDOW: usize = 2 << 20;

#[derive(Default)]
struct Way {
    on_it: Mutex<(VecDeque<(Instant, Vec<u8>)>, usize)>,
    moved: Condvar,
}

impl Way {
    /// No bytes: the end.
    fn put(&self, at: Instant, b: Vec<u8>) {
        let mut q = self.on_it.lock().unwrap();
        while q.1 >= WINDOW {
            q = self.moved.wait(q).unwrap();
        }
        q.1 += b.len();
        q.0.push_back((at, b));
        self.moved.notify_all();
    }

    fn take(&self) -> Vec<u8> {
        let mut q = self.on_it.lock().unwrap();
        loop {
            let now = Instant::now();
            q = match q.0.front() {
                None => self.moved.wait(q).unwrap(),
                Some((at, _)) if *at > now => {
                    let left = *at - now;
                    drop(q);
                    std::thread::sleep(left);
                    self.on_it.lock().unwrap()
                }
                Some(_) => break,
            };
        }
        let (_, b) = q.0.pop_front().unwrap();
        q.1 -= b.len();
        self.moved.notify_all();
        b
    }
}

/// Carry one direction, until its end.
fn carry(mut from: TcpStream, mut to: TcpStream, half: Duration, not_before: Instant) {
    let way = Arc::new(Way::default());
    let w = way.clone();
    let t = std::thread::spawn(move || {
        let mut broken = false;
        loop {
            let b = w.take();
            if b.is_empty() {
                break;
            }
            // What comes after an error is still taken, so that the other
            // thread is never left waiting.
            broken = broken || to.write_all(&b).is_err();
            if broken {
                let _ = to.shutdown(Shutdown::Both);
            }
        }
        let _ = to.shutdown(Shutdown::Write);
    });
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = from.read(&mut buf).unwrap_or(0);
        way.put((Instant::now() + half).max(not_before), buf[..n].to_vec());
        if n == 0 {
            break;
        }
    }
    let _ = t.join();
}

fn serve(l: TcpListener, target: String, round: Duration) {
    for a in l.incoming().flatten() {
        let (target, half) = (target.clone(), round / 2);
        std::thread::spawn(move || -> Result<()> {
            let shaken = Instant::now() + round + half;
            let b = TcpStream::connect(&target)?;
            a.set_nodelay(true)?;
            b.set_nodelay(true)?;
            let (a2, b2) = (a.try_clone()?, b.try_clone()?);
            let t = std::thread::spawn(move || carry(b2, a2, half, shaken));
            carry(a, b, half, shaken);
            let _ = t.join();
            Ok(())
        });
    }
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let [_, listen, target, ms] = &a[..] else { anyhow::bail!("usage: kunai-far <listen address> <target address> <round trip in ms>") };
    let l = TcpListener::bind(listen).with_context(|| format!("listening on {listen}"))?;
    serve(l, target.clone(), Duration::from_secs_f64(ms.parse::<f64>()? / 1000.0));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An echo behind the proxy: what a new connection and a kept one take.
    #[test]
    fn a_round_trip_takes_as_long_as_it_should() {
        let echo = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = echo.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for s in echo.incoming().flatten() {
                std::thread::spawn(move || std::io::copy(&mut s.try_clone().unwrap(), &mut &s).map(|_| s.shutdown(Shutdown::Write)));
            }
        });
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let far = l.local_addr().unwrap();
        std::thread::spawn(move || serve(l, at, Duration::from_millis(60)));
        let t = Instant::now();
        let mut c = TcpStream::connect(far).unwrap();
        let mut trip = |n: usize| {
            let sent: Vec<u8> = (0..n).map(|i| (i * 7 % 251) as u8).collect();
            let (mut w, s) = (c.try_clone().unwrap(), sent.clone());
            let h = std::thread::spawn(move || w.write_all(&s).unwrap());
            let mut got = vec![0; n];
            c.read_exact(&mut got).unwrap();
            h.join().unwrap();
            assert!(got == sent);
        };
        trip(1);
        // The handshake's round trip and the byte's.
        let first = t.elapsed().as_millis();
        let t = Instant::now();
        trip(1);
        let kept = t.elapsed().as_millis();
        assert!((120..180).contains(&first) && (60..100).contains(&kept), "{first} ms, then {kept} ms");
        // 12 MiB need at least two more round trips than one byte does.
        let t = Instant::now();
        trip(12 << 20);
        assert!(t.elapsed().as_millis() >= 180, "{:?}", t.elapsed());
        c.shutdown(Shutdown::Write).unwrap();
        assert_eq!(c.read(&mut [0]).unwrap(), 0);
    }
}
