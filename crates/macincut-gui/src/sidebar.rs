use crate::{
    app::App,
    model::{Status, Task, bytes, clock, elapsed},
    theme::*,
};
use eframe::egui::{
    self, Align2, FontId, Frame, Margin, Panel, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2,
};
use std::sync::Arc;

const ROW: f32 = 68.;

#[derive(Clone, Copy)]
enum Apply {
    Format,
    Times,
    Whole,
}

fn queue_status(task: &Task, l: Lang) -> (String, egui::Color32) {
    let summary = match &task.plan {
        Err(macincut_core::Error::AlignedToStart {
            earlier_samples,
            sample_rate,
            ..
        }) => {
            let delta = elapsed(*earlier_samples, *sample_rate);
            return (
                format!("{} · {delta}", l.t("退至曲首", "To start")),
                WARNING,
            );
        }
        Ok(p) if task.destination(None).is_ok() => p.summary(),
        _ => return (l.t("需修改", "Check").into(), WARNING),
    };
    match task.status {
        Status::Done { .. } => (l.t("已完成", "Done").into(), GREEN),
        Status::Failed(_) => (l.t("失败", "Failed").into(), WARNING),
        Status::Pending
            if summary.mode == macincut_core::Mode::Aligned && summary.earlier_samples > 0 =>
        {
            let delta = elapsed(summary.earlier_samples, summary.source.sample_rate);
            let text = if l.0 {
                format!("提前 {delta}")
            } else {
                format!("{delta} earlier")
            };
            (text, RUST)
        }
        Status::Pending => (l.t("待裁切", "Ready").into(), LABEL),
    }
}

impl App {
    fn apply(&mut self, command: Apply) {
        let selected = &self.tasks[self.active];
        let rate = selected.info().sample_rate;
        let edit = selected.edit.clone();
        for task in &mut self.tasks {
            match command {
                Apply::Format => {
                    task.edit.container = edit.container;
                    task.edit.mode = edit.mode;
                }
                Apply::Times => {
                    let info = task.media.tracks[task.edit.track].info();
                    task.edit.apply_time(edit.span.clone(), rate, info);
                }
                Apply::Whole => task.edit.span = 0..task.info().duration_samples,
            }
            task.changed();
        }
        self.completed = None;
        self.timeline = Default::default();
    }

    pub fn sidebar(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let area = ui.max_rect();
        let enabled = self.batch.is_none();
        let section = |p: Panel, height| {
            p.exact_size(height)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::NONE
                        .fill(STAGE)
                        .inner_margin(Margin::symmetric(13, 9)),
                )
        };
        section(Panel::top("queue-heading"), 46.).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.strong(l.t("待裁切队列", "Clip queue"));
                tag(ui, self.tasks.len().to_string());
                right(ui, |ui| {
                    if ui
                        .add_enabled(
                            enabled
                                && (!self.tasks.is_empty()
                                    || self.importing()
                                    || !self.errors.is_empty()),
                            egui::Button::new(label(l.t("清空", "Clear"))).frame(false),
                        )
                        .clicked()
                    {
                        self.clear();
                    }
                });
            });
        });
        section(Panel::bottom("queue-actions"), 116.).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6., 6.);
            ui.label(label(l.t("批量应用到全部任务", "Apply to all clips")).strong());
            ui.add_enabled_ui(
                enabled && !self.tasks.is_empty() && !self.importing(),
                |ui| {
                    ui.spacing_mut().button_padding.x = 6.;
                    ui.horizontal(|ui| {
                        if ui
                            .button(l.t("同步格式和方式", "Copy format & mode"))
                            .clicked()
                        {
                            self.apply(Apply::Format);
                        }
                        if ui.button(l.t("同步起止时间", "Copy range")).clicked() {
                            self.apply(Apply::Times);
                        }
                    });
                    if ui
                        .button(l.t("全部选整轨", "Select all full tracks"))
                        .clicked()
                    {
                        self.apply(Apply::Whole);
                    }
                },
            );
        });
        let body = ui.available_rect_before_wrap();
        ui.spacing_mut().item_spacing.y = 0.;
        let mut focus = None;
        let mut remove = None;
        if self.tasks.is_empty() {
            ui.painter().text(
                pos2(body.center().x, body.top() + 40.),
                Align2::CENTER_CENTER,
                if self.importing() {
                    l.t("正在检查音轨…", "Inspecting tracks…")
                } else {
                    l.t("队列为空", "No clips yet")
                },
                FontId::proportional(13.),
                MUTED,
            );
        } else {
            let mut scroll = ScrollArea::vertical().auto_shrink([false, false]);
            if std::mem::take(&mut self.scroll_to_active) {
                scroll = scroll.vertical_scroll_offset(
                    ((self.active + 1) as f32 * ROW - body.height()).max(0.),
                );
            }
            scroll.show_rows(ui, ROW, self.tasks.len(), |ui, rows| {
                for i in rows {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                    let task = &self.tasks[i];
                    let resp = ui
                        .interact(rect, ui.id().with(("row", task.id)), Sense::click())
                        .on_hover_text(task.media.source.path().display().to_string());
                    if resp.clicked() {
                        focus = Some(i);
                    }
                    let selected = i == self.active;
                    let p = ui.painter_at(rect);
                    let bg = if selected {
                        SOFT
                    } else if resp.hovered() {
                        HOVER
                    } else {
                        SURFACE
                    };
                    p.rect_filled(rect, 0., bg);
                    p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1., BORDER));
                    if selected {
                        p.vline(rect.left() + 1.5, rect.y_range(), Stroke::new(3., ACCENT));
                    }
                    let x = rect.left() + 14.;
                    let edge = rect.right() - 14.;
                    let y = rect.top() + 21.;
                    let (state, color) = if let Some(batch) = &self.batch
                        && batch.current == i
                    {
                        (format!("{}%", batch.percent), RUST)
                    } else {
                        queue_status(task, l)
                    };
                    let status = p.text(
                        pos2(edge - if enabled { 25. } else { 0. }, y),
                        Align2::RIGHT_CENTER,
                        state,
                        FontId::proportional(12.),
                        color,
                    );
                    let mut job = egui::text::LayoutJob::single_section(
                        task.media.name(),
                        egui::TextFormat::simple(FontId::monospace(13.), INK),
                    );
                    let same = |t: &&crate::model::Task| Arc::ptr_eq(&task.media, &t.media);
                    let mut name_right = status.left() - 9.;
                    if self.tasks.iter().filter(same).nth(1).is_some() {
                        let number = self.tasks[..=i].iter().filter(same).count();
                        let seg = p.text(
                            pos2(name_right, y),
                            Align2::RIGHT_CENTER,
                            format!("{} {number}", l.t("片段", "Clip")),
                            FontId::proportional(11.5),
                            RUST,
                        );
                        name_right = seg.left() - 7.;
                    }
                    job.wrap =
                        egui::text::TextWrapping::truncate_at_width((name_right - x).max(5.));
                    let name = p.layout_job(job);
                    p.galley(pos2(x, y - name.size().y / 2.), name, INK);
                    if enabled {
                        let close = Rect::from_center_size(pos2(edge - 4., y), vec2(23., 25.));
                        let del = ui
                            .interact(close, resp.id.with("delete"), Sense::click())
                            .on_hover_text(l.t("移除", "Remove"));
                        p.text(
                            close.center(),
                            Align2::CENTER_CENTER,
                            "×",
                            FontId::proportional(18.),
                            if del.hovered() { WARNING } else { LABEL },
                        );
                        if del.clicked() {
                            remove = Some(i);
                        }
                    }
                    let rate = task.info().sample_rate;
                    let range = &task.edit.span;
                    let compact = |sample| {
                        let s = clock(sample, rate);
                        if rect.width() < 330. {
                            s[..s.len() - 4].to_owned()
                        } else {
                            s
                        }
                    };
                    let size = match &task.status {
                        Status::Done { bytes: n, .. } => bytes(*n),
                        _ if task.plan.is_err() => "—".to_string(),
                        _ => format!("≈{}", bytes(task.payload)),
                    };
                    let y = y + 24.;
                    p.text(
                        pos2(x, y),
                        Align2::LEFT_CENTER,
                        format!("{} – {}", compact(range.start), compact(range.end)),
                        FontId::monospace(11.5),
                        LABEL,
                    );
                    p.text(
                        pos2(edge, y),
                        Align2::RIGHT_CENTER,
                        format!(".{} · {size}", task.ext()),
                        FontId::monospace(11.5),
                        LABEL,
                    );
                }
            });
        }
        let p = ui.painter();
        p.vline(area.right() - 0.5, area.y_range(), Stroke::new(1., RULE));
        for y in [body.top(), body.bottom()] {
            p.hline(area.x_range(), y, Stroke::new(1., BORDER));
        }
        if let Some(i) = remove {
            self.tasks.remove(i);
            let next = self
                .active
                .saturating_sub(usize::from(i < self.active))
                .min(self.tasks.len().saturating_sub(1));
            self.focus(next);
            self.completed = None;
        } else if let Some(i) = focus
            && self.active != i
        {
            self.focus(i);
            self.scroll_to_active = false;
        }
    }
}
