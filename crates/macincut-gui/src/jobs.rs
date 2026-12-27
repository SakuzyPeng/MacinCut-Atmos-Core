use crate::model::{Media, Status, Task};
use macincut_core::{ClipPlan, Error, Phase, Progress};
use macincut_files::Destination;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
};

pub struct Worker<T> {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<T>>,
}

impl<T: Send + 'static> Worker<T> {
    pub fn start(
        name: &str,
        run: impl FnOnce(&AtomicBool) -> T + Send + 'static,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let token = stop.clone();
        let handle = thread::Builder::new()
            .name(name.to_owned())
            .stack_size(16 << 20)
            .spawn(move || run(&token))?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn poll(&mut self) -> Option<Result<T, String>> {
        if !self.handle.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.handle
                .take()?
                .join()
                .map_err(|_| "Worker terminated unexpectedly".to_owned()),
        )
    }
}

impl<T> Drop for Worker<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Let tempfile cleanup finish even if the user closes the window.
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Item {
    media: Arc<Media>,
    path: PathBuf,
    plan: Arc<ClipPlan>,
}

enum Event {
    Progress(usize, Phase, u64),
    Finished(usize, Status),
}

pub struct Batch {
    worker: Worker<bool>,
    events: Receiver<Event>,
    pub current: usize,
    pub phase: Phase,
    pub percent: u64,
    pub cancelling: bool,
}

impl Batch {
    pub fn start(tasks: &[Task], folder: Option<&Path>, replace: bool) -> Result<Self, String> {
        let items: Vec<Item> = tasks
            .iter()
            .map(|task| {
                Ok(Item {
                    media: task.media.clone(),
                    path: task.destination(folder)?,
                    plan: task.plan.as_ref().map_err(ToString::to_string)?.clone(),
                })
            })
            .collect::<Result<_, String>>()?;
        let (tx, events) = mpsc::channel();
        let worker = Worker::start("macincut-export", move |stop| {
            run(&items, replace, stop, |event| {
                let _ = tx.send(event);
            })
        })
        .map_err(|e| e.to_string())?;
        Ok(Self {
            worker,
            events,
            current: 0,
            phase: Phase::Copy,
            percent: 0,
            cancelling: false,
        })
    }

    pub fn cancel(&mut self) {
        self.cancelling = true;
        self.worker.cancel();
    }

    pub fn poll(&mut self, tasks: &mut [Task]) -> Option<Result<bool, String>> {
        let finished = self.worker.poll();
        for event in self.events.try_iter() {
            match event {
                Event::Progress(i, phase, percent) => {
                    self.current = i;
                    self.phase = phase;
                    self.percent = percent;
                }
                Event::Finished(i, status) => tasks[i].status = status,
            }
        }
        finished
    }
}

fn run(items: &[Item], replace: bool, stop: &AtomicBool, mut send: impl FnMut(Event)) -> bool {
    let inputs: Vec<_> = items.iter().map(|item| item.media.source.path()).collect();
    // Resolve directory aliases before any output is touched. On a
    // case-insensitive volume two rows may otherwise replace each other.
    let mut names = HashSet::new();
    let mut conflicts = HashSet::new();
    let keys: Vec<_> = items
        .iter()
        .map(|item| {
            let parent = item.path.parent().unwrap_or(Path::new("."));
            let filename = item
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            let key = parent
                .canonicalize()
                .unwrap_or_else(|_| parent.to_owned())
                .join(filename);
            if !names.insert(key.clone()) {
                conflicts.insert(key.clone());
            }
            key
        })
        .collect();
    for (i, item) in items.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let mut last = None;
        let mut monitor = |p: Progress| {
            let raw = (p.completed * 100 / p.total.max(1)).min(100);
            let percent = match p.phase {
                Phase::Copy => raw / 2,
                Phase::Scan | Phase::CheckContainer => 50 + raw / 4,
                Phase::Compare => 75 + raw / 4,
            };
            if last != Some((p.phase, percent)) {
                last = Some((p.phase, percent));
                send(Event::Progress(i, p.phase, percent));
            }
            !stop.load(Ordering::Relaxed)
        };
        let result = (|| {
            if conflicts.contains(&keys[i]) {
                return Err(Error::Request("duplicate output in this batch".into()));
            }
            let dest = Destination {
                path: &item.path,
                inputs: &inputs,
                replace,
            };
            let src = &item.media.source;
            dest.publish(src, &mut src.reader()?, &item.plan, stop, &mut monitor)
        })();
        let outcome = match result {
            Ok(report) => Status::Done {
                path: item.path.clone(),
                bytes: report.output_bytes,
            },
            Err(Error::Cancelled) => return true,
            Err(error) => Status::Failed(format!("{}\n{error}", item.path.display())),
        };
        send(Event::Finished(i, outcome));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Container;
    use std::fs;

    fn finish(tasks: &mut [Task], replace: bool) {
        let mut batch = Batch::start(tasks, None, replace).unwrap();
        loop {
            if let Some(done) = batch.poll(tasks) {
                assert!(!done.unwrap());
                break;
            }
            thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn two_clips_and_collision_protection() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("音乐.mp4");
        fs::write(
            &input,
            include_bytes!("../../macincut-core/tests/fixtures/moving.mp4"),
        )
        .unwrap();
        let media = Media::load(&input, &AtomicBool::new(false)).unwrap();
        let one = Task::new(1, media);
        let two = one.segment(2);
        let mut tasks = [one, two];
        tasks[1].edit.container = Container::Raw;
        tasks[1].changed();
        finish(&mut tasks, false);
        for task in &tasks {
            let Status::Done { path, bytes } = &task.status else {
                panic!("export failed")
            };
            assert_eq!(fs::metadata(path).unwrap().len(), *bytes);
            let reopened = Media::load(path, &AtomicBool::new(false)).unwrap();
            assert_eq!(
                reopened.tracks[0].info().duration_samples,
                task.plan.as_ref().unwrap().summary().duration_samples
            );
        }
        let existing = tasks[0].destination(None).unwrap();
        fs::write(&existing, b"keep").unwrap();
        tasks[1].stem = tasks[0].stem.clone();
        tasks[1].auto_name = false;
        tasks[1].edit.container = Container::M4a;
        tasks[1].changed();
        finish(&mut tasks, true);
        assert!(tasks.iter().all(|t| matches!(t.status, Status::Failed(_))));
        assert_eq!(fs::read(existing).unwrap(), b"keep");
    }

    #[test]
    fn cancel_during_second_copy_keeps_only_the_verified_first_file() {
        let dir = tempfile::tempdir().unwrap();
        let input = Path::new("../macincut-core/tests/fixtures/moving.mp4");
        let stop = AtomicBool::new(false);
        let media = Media::load(input, &stop).unwrap();
        let make = |id| {
            let t = Task::new(id, media.clone());
            Item {
                media: media.clone(),
                path: t.destination(Some(dir.path())).unwrap(),
                plan: t.plan.unwrap(),
            }
        };
        let items = [make(1), make(2), make(3)];
        let mut done = Vec::new();
        let cancelled = run(&items, false, &stop, |e| match e {
            Event::Progress(1, Phase::Copy, _) => stop.store(true, Ordering::Relaxed),
            Event::Finished(i, Status::Done { .. }) => done.push(i),
            _ => {}
        });
        assert!(cancelled);
        assert_eq!(done, [0]);
        assert!(items[0].path.is_file());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
