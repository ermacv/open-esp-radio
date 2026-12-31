//! A line written whole.

use embedded_io_async::Write;

/// The writer took no more of the line.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Refused;

/// Write all of `bytes` to `out`. The trait's own `write_all` panics at a writer that takes nothing.
///
/// # Errors
///
/// The writer failed, took nothing, or said that it took more than it was given: what it took of
/// the line is out.
pub(crate) async fn write_whole(out: &mut impl Write, bytes: &[u8]) -> Result<(), Refused> {
    let mut left = bytes;
    while !left.is_empty() {
        let taken = out.write(left).await.map_err(|_| Refused)?;
        if taken == 0 {
            return Err(Refused);
        }
        left = left.get(taken..).ok_or(Refused)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use core::convert::Infallible;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use super::*;

    /// Takes so many octets a call as `says` has for it, and nothing behind its end.
    struct Takes {
        says: &'static [usize],
        out: Vec<u8>,
    }

    impl embedded_io_async::ErrorType for Takes {
        type Error = Infallible;
    }

    impl Write for Takes {
        async fn write(&mut self, bytes: &[u8]) -> Result<usize, Infallible> {
            let Some((taken, rest)) = self.says.split_first() else {
                return Ok(0);
            };
            self.says = rest;
            self.out.extend(bytes.iter().take(*taken));
            Ok(*taken)
        }

        async fn flush(&mut self) -> Result<(), Infallible> {
            Ok(())
        }
    }

    fn written(says: &'static [usize]) -> (Result<(), Refused>, Vec<u8>) {
        let mut out = Takes {
            says,
            out: Vec::new(),
        };
        let result = {
            let write = pin!(write_whole(&mut out, b"line"));
            match write.poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(result) => result,
                Poll::Pending => panic!("the writer never waits"),
            }
        };
        (result, out.out)
    }

    #[test]
    fn a_line_goes_out_in_as_many_parts_as_the_writer_takes() {
        assert_eq!(written(&[1, 3]), (Ok(()), b"line".to_vec()));
    }

    #[test]
    fn a_writer_that_takes_nothing_or_too_much_refuses_the_line() {
        assert_eq!(written(&[3]), (Err(Refused), b"lin".to_vec()));
        assert_eq!(written(&[5]).0, Err(Refused));
    }
}
