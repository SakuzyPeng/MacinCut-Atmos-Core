//! Shared filesystem boundary for CLI and desktop cuts.
#![forbid(unsafe_code)]
use macincut_core::{ClipPlan, ClipReport, Error, Monitor, Result};
use std::{
    fs::{File, Metadata},
    io::BufReader,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl From<Metadata> for Stamp {
    fn from(m: Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: m.len(),
            modified: m.modified().ok(),
            #[cfg(unix)]
            identity: (m.dev(), m.ino()),
        }
    }
}

/// A path and the file revision that was indexed. Each reader has its own
/// cursor so a waveform worker never moves the exporter's file position.
#[derive(Debug)]
pub struct Source {
    path: PathBuf,
    stamp: Stamp,
}

impl Source {
    pub fn open(path: &Path) -> Result<(Self, BufReader<File>)> {
        let file = File::open(path)?;
        let stamp = Stamp::from(file.metadata()?);
        Ok((
            Self {
                path: path.to_owned(),
                stamp,
            },
            BufReader::new(file),
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn reader(&self) -> Result<BufReader<File>> {
        let file = File::open(&self.path)?;
        self.validate(&file)?;
        Ok(BufReader::new(file))
    }

    pub fn validate(&self, file: &File) -> Result<()> {
        if Stamp::from(file.metadata()?) != self.stamp
            || Stamp::from(self.path.metadata()?) != self.stamp
        {
            return Err(Error::Verification(format!(
                "source changed: {}",
                self.path.display()
            )));
        }
        Ok(())
    }
}

/// Protect every input of a batch, even when replacement is enabled.
pub struct Destination<'a> {
    pub path: &'a Path,
    pub replace: bool,
    pub inputs: &'a [&'a Path],
}

impl Destination<'_> {
    pub fn check(&self) -> Result<()> {
        if self.path.try_exists()? {
            for input in self.inputs {
                if same_file::is_same_file(input, self.path)? {
                    return Err(Error::Request("output refers to input file".into()));
                }
            }
            if !self.replace {
                return Err(Error::Request("destination exists".into()));
            }
            if !self.path.is_file() {
                return Err(Error::Request("destination is not a file".into()));
            }
        }
        Ok(())
    }

    /// Write, read back, verify and sync in the destination directory.
    /// Any failure, including a late cancellation, drops only the scratch file.
    pub fn publish(
        &self,
        source: &Source,
        reader: &mut BufReader<File>,
        plan: &ClipPlan,
        stop: &AtomicBool,
        cb: &mut Monitor<'_>,
    ) -> Result<ClipReport> {
        self.check()?;
        source.validate(reader.get_ref())?;
        let dir = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::Builder::new()
            .prefix(".macincut-")
            .tempfile_in(dir)?;
        let report = macincut_core::execute(
            reader,
            file.as_file_mut(),
            plan,
            Some(&macincut_gpac::Gpac::bundled()),
            cb,
        )?;
        file.as_file().sync_all()?;
        source.validate(reader.get_ref())?;
        self.check()?;
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if self.replace {
            file.persist(self.path)
        } else {
            file.persist_noclobber(self.path)
        }
        .map_err(|e| Error::Io(e.error))?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_other_inputs_late_cancel_and_stale_plans() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("music.mp4");
        let other = dir.path().join("other.mp4");
        let output = dir.path().join("clip.mp4");
        std::fs::write(
            &path,
            include_bytes!("../../macincut-core/tests/fixtures/moving.mp4"),
        )
        .unwrap();
        std::fs::write(&other, b"other").unwrap();
        let inputs = [path.as_path(), other.as_path()];
        let (source, mut reader) = Source::open(&path).unwrap();
        let plan = macincut_core::plan(
            &mut reader,
            &macincut_core::ClipRequest::new(macincut_core::Format::Mp4),
            &mut |_| true,
        )
        .unwrap();
        let dest = Destination {
            path: &output,
            replace: true,
            inputs: &inputs,
        };
        std::fs::hard_link(&other, &output).unwrap();
        assert!(dest.check().is_err());
        std::fs::remove_file(&output).unwrap();
        std::fs::write(&output, b"old").unwrap();
        assert!(matches!(
            dest.publish(
                &source,
                &mut reader,
                &plan,
                &AtomicBool::new(true),
                &mut |_| true
            ),
            Err(Error::Cancelled)
        ));
        assert_eq!(std::fs::read(&output).unwrap(), b"old");
        assert_eq!(dir.path().read_dir().unwrap().count(), 3);
        std::fs::write(&path, b"modified").unwrap();
        assert!(source.reader().is_err());
    }
}
