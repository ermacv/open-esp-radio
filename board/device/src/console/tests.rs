use super::*;
use std::sync::Mutex;

/// Whether `flag` is raised by another thread within a bounded number of
/// turns given away: a direction that waits for the other fails the test
/// instead of holding it.
fn raised(flag: &AtomicBool) -> bool {
    (0..1_000_000).any(|_| {
        std::thread::yield_now();
        flag.load(Ordering::SeqCst)
    })
}

/// A board's end of the console, for a read.
struct Read<F>(F);

impl<F: FnMut(&mut [u8]) -> io::Result<usize>> io::Read for Read<F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (self.0)(buffer)
    }
}

/// A board's end of the console, for a write.
struct Write<F>(F);

impl<F: FnMut(&[u8]) -> io::Result<usize>> io::Write for Write<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.0)(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn silence() -> io::Result<usize> {
    Err(io::ErrorKind::TimedOut.into())
}

#[test]
fn a_request_reaches_a_board_that_says_nothing_while_its_read_waits() {
    let (stop, reading, written) = (
        AtomicBool::new(false),
        AtomicBool::new(false),
        AtomicBool::new(false),
    );
    let while_it_read = AtomicBool::new(false);
    let sent = Mutex::new(Vec::new());
    // The board's one read lasts until the request is there.
    let reader = Read(|_: &mut [u8]| {
        reading.store(true, Ordering::SeqCst);
        while_it_read.store(raised(&written), Ordering::SeqCst);
        stop.store(true, Ordering::SeqCst);
        silence()
    });
    let writer = Write(|bytes: &[u8]| {
        sent.lock().unwrap().extend_from_slice(bytes);
        written.store(true, Ordering::SeqCst);
        Ok(bytes.len())
    });
    let mut requests = vec![b"request".to_vec()];
    let input = |_| {
        // The request comes when the read already waits.
        raised(&reading);
        requests.pop().ok_or(mpsc::RecvTimeoutError::Timeout)
    };
    carry(reader, writer, input, |_: &[u8]| {}, &stop).unwrap();
    assert!(while_it_read.load(Ordering::SeqCst));
    assert_eq!(*sent.lock().unwrap(), b"request");
}

#[test]
fn a_board_is_read_after_its_input_ended_and_past_a_silence_until_the_stop() {
    let stop = AtomicBool::new(false);
    // It says nothing for a while between the two.
    let mut said = vec![Some(&b"two"[..]), None, Some(b"one")];
    let reader = Read(|buffer: &mut [u8]| {
        let Some(words) = said.pop() else {
            stop.store(true, Ordering::SeqCst);
            return silence();
        };
        let Some(words) = words else {
            return silence();
        };
        buffer[..words.len()].copy_from_slice(words);
        Ok(words.len())
    });
    let writer = Write(|_: &[u8]| -> io::Result<usize> { panic!("nothing is written") });
    let heard = Mutex::new(Vec::new());
    carry(
        reader,
        writer,
        |_| Err(mpsc::RecvTimeoutError::Disconnected),
        |bytes: &[u8]| heard.lock().unwrap().extend_from_slice(bytes),
        &stop,
    )
    .unwrap();
    assert_eq!(*heard.lock().unwrap(), b"onetwo");
}

#[test]
fn a_failure_of_either_direction_ends_both() {
    let never = AtomicBool::new(false);
    // Each other direction goes on by itself for a bounded number of turns
    // and says so if nothing ends it.
    let turns = || {
        let mut left = 1_000_000_u32;
        move || {
            std::thread::yield_now();
            left = left.checked_sub(1).expect("the other direction ends it");
        }
    };
    let mut turn = turns();
    let read = carry(
        Read(|_: &mut [u8]| Err(io::ErrorKind::BrokenPipe.into())),
        Write(|bytes: &[u8]| Ok(bytes.len())),
        |_| {
            turn();
            Err(mpsc::RecvTimeoutError::Timeout)
        },
        |_: &[u8]| {},
        &never,
    );
    assert_eq!(read.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    let mut turn = turns();
    let written = carry(
        Read(|_: &mut [u8]| {
            turn();
            silence()
        }),
        Write(|_: &[u8]| Err(io::ErrorKind::PermissionDenied.into())),
        |_| Ok(b"request".to_vec()),
        |_: &[u8]| {},
        &never,
    );
    assert_eq!(written.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}
