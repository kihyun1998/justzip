use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Extent {
    pub(crate) offset: u64,
    pub(crate) length: u64,
}

#[derive(Debug)]
pub(crate) struct Map {
    extents: std::vec::IntoIter<Extent>,
    current: Option<Extent>,
    position: u64,
    size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stretch {
    Data(u64),
    Hole(u64),
    End,
}

impl Map {
    pub(crate) fn new(extents: Vec<Extent>, size: u64, stored: u64) -> Result<Self, Error> {
        let (mut end, mut total) = (0, 0);
        for extent in &extents {
            if extent.offset < end {
                return Err(wrong_map());
            }
            end = extent
                .offset
                .checked_add(extent.length)
                .ok_or_else(wrong_map)?;
            total += extent.length;
        }
        if end > size || total != stored {
            return Err(wrong_map());
        }
        let mut extents = extents.into_iter();
        let current = extents.next();
        Ok(Self {
            extents,
            current,
            position: 0,
            size,
        })
    }

    pub(crate) fn next(&mut self) -> Stretch {
        while let Some(extent) = self.current {
            if self.position < extent.offset {
                return Stretch::Hole(extent.offset - self.position);
            }
            let end = extent.offset + extent.length;
            if self.position < end {
                return Stretch::Data(end - self.position);
            }
            self.current = self.extents.next();
        }
        match self.size - self.position {
            0 => Stretch::End,
            left => Stretch::Hole(left),
        }
    }

    pub(crate) fn advance(&mut self, count: u64) {
        self.position += count;
    }
}

pub(crate) fn wrong_map() -> Error {
    Error::damaged("the map of a sparse file is wrong")
}
