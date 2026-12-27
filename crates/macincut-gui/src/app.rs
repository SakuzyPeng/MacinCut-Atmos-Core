use crate::{
    jobs::{Batch, Worker},
    model::{Media, Status, Task, bytes},
    theme::*,
    timeline::Timeline,
    wave,
};
use eframe::egui::{self, Align2, Color32, FontId, Frame, Margin, Panel, RichText, Stroke, Ui};
use macincut_core::Phase;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

struct Loading {
    path: PathBuf,
    worker: Worker<macincut_core::Result<Arc<Media>>>,
}
struct Analysis {
    media: Arc<Media>,
    track: usize,
    worker: Worker<macincut_core::Result<wave::Peaks>>,
    percent: Arc<AtomicUsize>,
}

pub struct App {
    pub lang: Lang,
    pub tasks: Vec<Task>,
    pub active: usize,
    next_id: u64,
    pub timeline: Timeline,
    pub details: bool,
    pub batch: Option<Batch>,
    pub folder: Option<PathBuf>,
    replace: bool,
    pub errors: Vec<String>,
    pub completed: Option<bool>,
    pub scroll_to_active: bool,
    queue: VecDeque<PathBuf>,
    loading: Option<Loading>,
    analysis: Option<Analysis>,
    run_requested: bool,
}

impl App {
    pub fn new(paths: Vec<PathBuf>) -> Self {
        Self {
            lang: Lang::system(),
            tasks: vec![],
            active: 0,
            next_id: 1,
            timeline: Timeline::default(),
            details: false,
            batch: None,
            folder: None,
            replace: false,
            errors: vec![],
            completed: None,
            scroll_to_active: false,
            queue: paths.into(),
            loading: None,
            analysis: None,
            run_requested: false,
        }
    }

    pub fn focus(&mut self, index: usize) {
        self.active = index;
        self.timeline = Timeline::default();
        self.scroll_to_active = true;
    }

    pub fn segment(&mut self) {
        let task = self.tasks[self.active].segment(self.next_id);
        self.next_id += 1;
        self.tasks.insert(self.active + 1, task);
        self.focus(self.active + 1);
        self.completed = None;
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        if let Some(loading) = self.loading.take() {
            loading.worker.cancel();
        }
        self.tasks.clear();
        self.focus(0);
        self.completed = None;
        self.errors.clear();
    }

    pub fn importing(&self) -> bool {
        !self.queue.is_empty() || self.loading.is_some()
    }

    pub fn pick(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter(
                self.lang.t("空间音频", "Spatial audio"),
                &["m4a", "mp4", "ac4", "ec3", "eac3"],
            )
            .add_filter(self.lang.t("所有文件", "All files"), &["*"])
            .pick_files()
        {
            self.queue.extend(paths);
        }
    }

    fn import(&mut self, media: Arc<Media>) {
        let id = self.next_id;
        self.next_id += 1;
        self.tasks.push(Task::new(id, media));
        if self.tasks.len() == 1 {
            self.focus(0);
        }
        self.completed = None;
    }

    fn poll_imports(&mut self) {
        if let Some(job) = &mut self.loading
            && let Some(result) = job.worker.poll()
        {
            let path = job.path.display().to_string();
            self.loading = None;
            match result.and_then(|res| res.map_err(|e| e.to_string())) {
                Ok(media) => self.import(media),
                Err(e) => self.errors.push(format!("{path}\n{e}")),
            }
        }
        if self.loading.is_none()
            && let Some(path) = self.queue.pop_front()
        {
            if let Some(task) = self.tasks.iter().find(|t| t.media.source.path() == path) {
                self.import(task.media.clone());
                return;
            }
            let input = path.clone();
            match Worker::start("macincut-index", move |stop| Media::load(&input, stop)) {
                Ok(worker) => self.loading = Some(Loading { path, worker }),
                Err(e) => self.errors.push(e.to_string()),
            }
        }
    }

    pub fn wave_progress(&self) -> usize {
        self.analysis
            .as_ref()
            .map_or(0, |job| job.percent.load(Ordering::Relaxed))
    }

    fn poll_analysis(&mut self) {
        let active = self.tasks.get(self.active);
        if let Some(job) = &mut self.analysis {
            if let Some(result) = job.worker.poll() {
                if !matches!(result, Ok(Err(macincut_core::Error::Cancelled))) {
                    let wave = result.and_then(|r| r.map_err(|e| e.to_string()));
                    let _ = job.media.waves[job.track].set(wave);
                }
                self.analysis = None;
            } else {
                if !active
                    .is_some_and(|t| Arc::ptr_eq(&job.media, &t.media) && t.edit.track == job.track)
                {
                    job.worker.cancel();
                }
                return;
            }
        }
        if let Some(task) = active
            && task.media.waves[task.edit.track].get().is_none()
        {
            let media = task.media.clone();
            let track = task.edit.track;
            let percent = Arc::new(AtomicUsize::new(0));
            let progress = percent.clone();
            match Worker::start("macincut-peaks", move |stop| {
                wave::build(&media.source, &media.tracks[track], stop, &progress)
            }) {
                Ok(worker) => {
                    self.analysis = Some(Analysis {
                        media: task.media.clone(),
                        track,
                        worker,
                        percent,
                    })
                }
                Err(e) => {
                    let _ = task.media.waves[track].set(Err(e.to_string()));
                }
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_imports();
        self.poll_analysis();
        if let Some(batch) = &mut self.batch
            && let Some(result) = batch.poll(&mut self.tasks)
        {
            self.batch = None;
            match result {
                Ok(cancelled) => self.completed = Some(cancelled),
                Err(e) => self.errors.push(e),
            }
            if let Some(failed) = self
                .tasks
                .iter()
                .position(|t| matches!(t.status, Status::Failed(_)))
            {
                self.focus(failed);
            }
        }
        if self.batch.is_some() || self.importing() || self.analysis.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }

    fn ready(&self) -> bool {
        !self.tasks.is_empty()
            && !self.importing()
            && self.batch.is_none()
            && !self.timeline.invalid()
            && self
                .tasks
                .iter()
                .all(|task| task.plan.is_ok() && task.destination(self.folder.as_deref()).is_ok())
    }

    fn start(&mut self) {
        if !self.ready() {
            return;
        }
        match Batch::start(&self.tasks, self.folder.as_deref(), self.replace) {
            Ok(batch) => {
                self.completed = None;
                for task in &mut self.tasks {
                    task.status = Status::Pending;
                }
                self.batch = Some(batch);
            }
            Err(e) => self.errors.push(e),
        }
    }

    pub fn reveal(&mut self, path: PathBuf) {
        if let Err(e) = opener::reveal(path) {
            self.errors.push(e.to_string());
        }
    }

    fn top(&mut self, ui: &mut Ui) {
        let l = self.lang;
        ui.horizontal_centered(|ui| {
            mark(ui, 23.);
            ui.label(RichText::new("MacinCut").strong().size(19.));
            ui.add_space(3.);
            ui.label(label(
                l.t("无损空间音频裁切", "Lossless spatial audio trimmer"),
            ));
            if let Some(job) = &self.loading {
                ui.add_space(12.);
                ui.spinner();
                ui.label(label(format!(
                    "{}  {}",
                    l.t("正在读取", "Reading"),
                    self.queue.len() + 1
                )))
                .on_hover_text(job.path.display().to_string());
            }
            right(ui, |ui| {
                if ui.button(l.t("English", "简体中文")).clicked() {
                    self.lang.0 = !l.0;
                }
                if ui
                    .add_enabled(
                        self.batch.is_none(),
                        egui::Button::new(l.t("＋ 添加音频文件…", "+ Add audio files…")),
                    )
                    .clicked()
                {
                    self.pick();
                }
            });
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        let l = self.lang;
        if let Some(batch) = &mut self.batch {
            let stage = match batch.phase {
                Phase::Copy => l.t("正在复制", "Copying"),
                Phase::Scan | Phase::CheckContainer => l.t("检查封装", "Checking container"),
                Phase::Compare => l.t("校验音频包", "Verifying packets"),
            };
            let fraction =
                (batch.current as f32 + batch.percent as f32 / 100.) / self.tasks.len() as f32;
            ui.horizontal(|ui| {
                ui.strong(format!(
                    "{stage}   {} / {}",
                    batch.current + 1,
                    self.tasks.len()
                ));
                ui.add_sized(
                    [(ui.available_width() - 210.).max(100.), 26.],
                    egui::Label::new(mono(self.tasks[batch.current].media.name())).truncate(),
                );
                right(ui, |ui| {
                    let text = if batch.cancelling {
                        l.t("正在取消…", "Stopping…")
                    } else {
                        l.t("取消", "Cancel")
                    };
                    if ui
                        .add_enabled(!batch.cancelling, egui::Button::new(text))
                        .clicked()
                    {
                        batch.cancel();
                    }
                    ui.label(mono(format!("{:.0}%", fraction * 100.)));
                });
            });
            ui.add(
                egui::ProgressBar::new(fraction)
                    .fill(ACCENT)
                    .corner_radius(0.)
                    .desired_height(6.),
            );
            return;
        }
        ui.horizontal_centered(|ui| {
            ui.label(label(l.t("输出目录", "Save to")));
            let custom = self.folder.is_some();
            let mut choice = custom;
            choices(
                ui,
                &mut choice,
                &[
                    (false, l.t("原文件同目录", "Source folder"), true),
                    (true, l.t("指定目录", "Custom"), true),
                ],
            );
            let change = custom && ui.button(l.t("更改…", "Change…")).clicked();
            if change || choice != custom {
                if !choice {
                    self.folder = None;
                } else if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.folder = Some(dir);
                }
            }
            if let Some(dir) = &self.folder {
                let text = dir.display().to_string();
                ui.add_sized(
                    [(ui.available_width() - 365.).clamp(70., 360.), 26.],
                    egui::Label::new(label(&text)).truncate(),
                )
                .on_hover_text(text);
            }
            right(ui, |ui| {
                let text = if self.tasks.len() > 1 {
                    format!(
                        "{}  ({})",
                        l.t("批量裁切并保存", "Export clips"),
                        self.tasks.len()
                    )
                } else {
                    l.t("裁切并保存", "Cut and save").to_owned()
                };
                if primary(ui, text, self.ready()).clicked() {
                    self.run_requested = true;
                }
                ui.add_space(6.);
                ui.checkbox(&mut self.replace, l.t("覆盖同名", "Replace existing"));
            });
        });
    }

    fn result(&mut self, ui: &mut Ui, cancelled: bool) {
        let l = self.lang;
        let mut done = vec![];
        let mut total = 0;
        for task in &self.tasks {
            if let Status::Done { path, bytes } = &task.status {
                done.push(path.clone());
                total += bytes;
            }
        }
        let prefix = if cancelled {
            l.t("已取消，已保存", "Stopped · Saved")
        } else {
            l.t("已通过校验并保存", "Verified and saved")
        };
        let color = if done.len() == self.tasks.len() {
            GREEN
        } else {
            WARNING
        };
        ui.horizontal_centered(|ui| {
            ui.colored_label(
                color,
                format!(
                    "{prefix}  {} / {}    ·    {}",
                    done.len(),
                    self.tasks.len(),
                    bytes(total)
                ),
            );
            right(ui, |ui| {
                if ui.button(l.t("关闭", "Dismiss")).clicked() {
                    self.completed = None;
                }
                if let Some(path) = done.first()
                    && ui.button(l.t("显示输出文件", "Show export")).clicked()
                {
                    self.reveal(path.clone());
                }
            });
        });
    }

    fn layout(&mut self, root: &mut Ui) {
        let ctx = root.ctx().clone();
        let l = self.lang;
        if self.batch.is_none() {
            let dropped = ctx.input_mut(|i| {
                std::mem::take(&mut i.raw.dropped_files)
                    .into_iter()
                    .map(|f| f.path().to_owned())
                    .collect::<Vec<_>>()
            });
            self.queue.extend(dropped);
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
                self.pick();
            }
        }
        let panel = |p: Panel, h, color| {
            p.exact_size(h)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::NONE
                        .fill(color)
                        .stroke(Stroke::new(1., BORDER))
                        .inner_margin(Margin::symmetric(17, 9)),
                )
        };
        panel(Panel::top("toolbar"), 56., SURFACE).show(root, |ui| self.top(ui));
        panel(Panel::bottom("output"), 66., SURFACE).show(root, |ui| self.footer(ui));
        if let Some(cancelled) = self.completed {
            panel(Panel::bottom("result"), 48., SAGE).show(root, |ui| self.result(ui, cancelled));
        }
        if !self.errors.is_empty() {
            panel(
                Panel::bottom("errors"),
                50.,
                Color32::from_rgb(246, 228, 225),
            )
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.colored_label(
                        WARNING,
                        format!("{} ({})", l.t("错误", "Error"), self.errors.len()),
                    );
                    let text = &self.errors[0];
                    ui.add_sized(
                        [ui.available_width() - 100., 27.],
                        egui::Label::new(text.replace('\n', " · ")).truncate(),
                    )
                    .on_hover_text(text);
                    right(ui, |ui| {
                        if ui.button(l.t("关闭", "Dismiss")).clicked() {
                            self.errors.remove(0);
                        }
                    });
                });
            });
        }
        let width = (root.available_width() * 0.323).clamp(294., 376.);
        Panel::left("queue")
            .resizable(false)
            .exact_size(width)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(SURFACE))
            .show(root, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(17, 15)))
            .show(root, |ui| {
                if self.tasks.is_empty() {
                    self.empty(ui);
                } else {
                    self.editor(ui);
                }
            });
        if self.run_requested {
            self.run_requested = false;
            self.start();
        }
        // Newly queued work is picked up by the next logic pass. A native
        // dialog may have consumed the last pending redraw while open.
        if !self.queue.is_empty() || self.batch.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        if !ctx.input(|i| i.raw.hovered_files.is_empty()) && self.batch.is_none() {
            let p = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop"),
            ));
            let rect = ctx.content_rect().shrink(12.);
            p.rect_filled(rect, 0., SURFACE.gamma_multiply(0.94));
            p.rect_stroke(rect, 0., Stroke::new(2., ACCENT), egui::StrokeKind::Inside);
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                l.t("松开以添加到队列", "Drop to add to queue"),
                FontId::proportional(20.),
                INK,
            );
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
    }
    fn ui(&mut self, root: &mut Ui, _: &mut eframe::Frame) {
        self.layout(root);
    }
}

#[cfg(test)]
mod tests;
