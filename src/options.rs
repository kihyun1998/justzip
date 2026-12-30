use std::ops::ControlFlow;

/// How much an archive may unpack to. Both limits have to be given, since a
/// small archive can unpack to far more than a disk holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes that may be written to files. They are counted as they
    /// are produced, whatever sizes the archive declares.
    pub max_bytes: u64,
    /// The most files, folders and links there may be. Every entry of the
    /// archive counts, one that is skipped too, and so does every folder made
    /// because an entry lies in it. The report names each skipped entry, in up
    /// to 4096 bytes, so this bounds the memory a run takes too.
    pub max_files: u64,
}

pub(crate) type Progress<'a> = Box<dyn FnMut(u64) -> ControlFlow<()> + 'a>;

/// How to unpack.
pub struct Options<'a> {
    pub(crate) limits: Limits,
    pub(crate) keep_completed_files: bool,
    pub(crate) progress: Option<Progress<'a>>,
}

impl<'a> Options<'a> {
    /// Options with these limits, which remove everything after a failure and
    /// report no progress.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            keep_completed_files: false,
            progress: None,
        }
    }

    /// Whether files that were complete before a stop or a failure stay. A
    /// file that was only partly written is removed either way.
    #[must_use]
    pub fn keep_completed_files(mut self, keep: bool) -> Self {
        self.keep_completed_files = keep;
        self
    }

    /// Calls `report` again and again while unpacking, with the number of
    /// bytes of the archive read so far. Unpacking ends with
    /// [`Error::Stopped`](crate::Error::Stopped) once it returns
    /// [`ControlFlow::Break`].
    #[must_use]
    pub fn on_progress(mut self, report: impl FnMut(u64) -> ControlFlow<()> + 'a) -> Self {
        self.progress = Some(Box::new(report));
        self
    }
}

impl std::fmt::Debug for Options<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("limits", &self.limits)
            .field("keep_completed_files", &self.keep_completed_files)
            .finish_non_exhaustive()
    }
}
