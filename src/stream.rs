use std::io::{self, Read};
use std::ops::ControlFlow;

use crate::Error;
use crate::options::Progress;

const CHUNK: usize = 64 * 1024;

const KEPT: usize = 8;

pub(crate) trait ByteStream {
    fn fill(&mut self) -> Result<&[u8], Error>;

    fn consume(&mut self, count: usize);

    fn report(&mut self) -> Result<(), Error>;

    fn read_full(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        let mut read = 0;
        while read < buffer.len() {
            let bytes = self.fill()?;
            if bytes.is_empty() {
                break;
            }
            let count = bytes.len().min(buffer.len() - read);
            buffer[read..read + count].copy_from_slice(&bytes[..count]);
            self.consume(count);
            read += count;
        }
        Ok(read)
    }
}

pub(crate) struct Source<'a, R> {
    reader: R,
    buffer: Box<[u8]>,
    start: usize,
    end: usize,
    total: u64,
    progress: Option<Progress<'a>>,
}

impl<'a, R: Read> Source<'a, R> {
    pub(crate) fn new(reader: R, progress: Option<Progress<'a>>) -> Self {
        Self {
            reader,
            buffer: vec![0; KEPT + CHUNK].into_boxed_slice(),
            start: KEPT,
            end: KEPT,
            total: 0,
            progress,
        }
    }

    pub(crate) fn unread(&mut self, count: usize) {
        self.start -= count;
    }
}

impl<R: Read> ByteStream for Source<'_, R> {
    fn fill(&mut self) -> Result<&[u8], Error> {
        if self.start == self.end {
            self.buffer.copy_within(self.end - KEPT..self.end, 0);
            self.start = KEPT;
            self.end = KEPT;
            let read = loop {
                match self.reader.read(&mut self.buffer[KEPT..]) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    result => break result?,
                }
            };
            self.end += read;
            self.total += read as u64;
            if read > 0 {
                self.report()?;
            }
        }
        Ok(&self.buffer[self.start..self.end])
    }

    fn consume(&mut self, count: usize) {
        self.start += count;
        debug_assert!(self.start <= self.end);
    }

    fn report(&mut self) -> Result<(), Error> {
        match &mut self.progress {
            Some(progress) => match progress(self.total) {
                ControlFlow::Continue(()) => Ok(()),
                ControlFlow::Break(()) => Err(Error::Stopped),
            },
            None => Ok(()),
        }
    }
}
