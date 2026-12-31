use crate::Error;
use crate::crc32::Crc32;
use crate::deflate::{Deflate, Deflate64, Format, Inflate, Status};
use crate::gzip::Gzip;
use crate::stream::ByteStream;
use crate::zip;

pub fn inflate<'a>(
    pieces: impl Iterator<Item = &'a [u8]>,
    output: impl FnMut(&[u8]),
) -> Result<(), Error> {
    decode::<Deflate>(pieces, output)
}

pub fn inflate64<'a>(
    pieces: impl Iterator<Item = &'a [u8]>,
    output: impl FnMut(&[u8]),
) -> Result<(), Error> {
    decode::<Deflate64>(pieces, output)
}

fn decode<'a, F: Format>(
    pieces: impl Iterator<Item = &'a [u8]>,
    mut output: impl FnMut(&[u8]),
) -> Result<(), Error> {
    let mut inflate = Inflate::<F>::new();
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

pub fn checksum_and_size(method: u16, content: &[u8]) -> (u32, u32) {
    let (mut checksum, mut size) = (Crc32::default(), 0u32);
    let mut count = |bytes: &[u8]| {
        checksum.update(bytes);
        size = size.wrapping_add(bytes.len() as u32);
    };
    let pieces = [content].into_iter();
    let _ = match method {
        8 => inflate(pieces, count),
        9 => inflate64(pieces, count),
        _ => {
            count(content);
            Ok(())
        }
    };
    (checksum.value(), size)
}

pub fn encrypt(strength: u8, password: &[u8], check_byte: u8, content: &[u8]) -> Vec<u8> {
    zip::encrypt(strength, password, check_byte, content)
}
