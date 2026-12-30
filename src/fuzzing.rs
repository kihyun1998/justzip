use crate::Error;
use crate::deflate::{Inflate, Status};
use crate::gzip::Gzip;
use crate::stream::ByteStream;

pub fn inflate<'a>(
    pieces: impl Iterator<Item = &'a [u8]>,
    mut output: impl FnMut(&[u8]),
) -> Result<(), Error> {
    let mut inflate = Inflate::new();
    for mut piece in pieces {
        loop {
            let (used, status) = inflate.step(piece)?;
            piece = &piece[used..];
            let count = inflate.output().len();
            output(inflate.output());
            inflate.consume(count);
            match status {
                Status::Done => return Ok(()),
                Status::NeedInput => break,
                Status::OutputFull => {}
            }
        }
    }
    Err(Error::damaged("the DEFLATE data is cut short"))
}

pub fn gunzip(archive: &[u8], mut output: impl FnMut(&[u8])) -> Result<(), Error> {
    let mut gzip = Gzip::new(archive, None)?;
    loop {
        let bytes = gzip.fill()?;
        if bytes.is_empty() {
            return Ok(());
        }
        output(bytes);
        let count = bytes.len();
        gzip.consume(count);
    }
}
