use std::io::{self, Read, Seek, SeekFrom};
use std::ops::ControlFlow;

use crate::Error;
use crate::options::Progress;

const CHUNK: usize = 64 * 1024;

const KEPT: usize = 8;

pub(crate) trait ByteStream {
    fn fill(&mut self) -> Result<&[u8], Error>;

    fn consume(&mut self, count: usize);

    fn show_progress(&mut self) -> Result<(), Error>;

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
    position: u64,
    length: u64,
    total: u64,
    counts_reading: bool,
    progress: Option<Progress<'a>>,
}

impl<'a, R: Read> Source<'a, R> {
    pub(crate) fn new(reader: R, progress: Option<Progress<'a>>) -> Self {
        Self {
            reader,
            buffer: vec![0; KEPT + CHUNK].into_boxed_slice(),
            start: KEPT,
            end: KEPT,
            position: 0,
            length: u64::MAX,
            total: 0,
            counts_reading: true,
            progress,
        }
    }

    pub(crate) fn count_reading(&mut self, counts: bool) {
        self.counts_reading = counts;
    }

    pub(crate) fn unread(&mut self, count: usize) {
        self.start -= count;
    }

    pub(crate) fn buffered(&self) -> &[u8] {
        &self.buffer[self.start..self.end]
    }
}

impl<'a, R: Read + Seek> Source<'a, R> {
    pub(crate) fn seekable(mut reader: R, progress: Option<Progress<'a>>) -> Result<Self, Error> {
        let length = reader.seek(SeekFrom::End(0))?;
        let mut source = Self::new(reader, progress);
        source.position = length;
        source.length = length;
        Ok(source)
    }

    pub(crate) fn length(&self) -> u64 {
        self.length
    }

    pub(crate) fn seek_to(&mut self, offset: u64) -> Result<(), Error> {
        let buffered = (self.end - KEPT) as u64;
        match self.position.checked_sub(offset) {
            Some(back) if back <= buffered => self.start = self.end - back as usize,
            _ => {
                self.reader.seek(SeekFrom::Start(offset))?;
                self.start = KEPT;
                self.end = KEPT;
                self.position = offset;
            }
        }
        Ok(())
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
            self.position += read as u64;
            if self.counts_reading {
                self.total += read as u64;
            }
            if read > 0 {
                self.show_progress()?;
            }
        }
        Ok(self.buffered())
    }

    fn consume(&mut self, count: usize) {
        self.start += count;
        debug_assert!(self.start <= self.end);
    }

    fn show_progress(&mut self) -> Result<(), Error> {
        match &mut self.progress {
            Some(progress) => match progress(self.total.min(self.length)) {
                ControlFlow::Continue(()) => Ok(()),
                ControlFlow::Break(()) => Err(Error::Stopped),
            },
            None => Ok(()),
        }
    }
}
