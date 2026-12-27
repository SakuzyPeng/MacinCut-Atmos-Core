use crate::{
    model::{Task, clock, parse_clock},
    theme::*,
};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::ops::Range;

#[derive(Clone, Copy)]
enum Drag {
    In,
    Out,
    Select(u64),
    Move { offset: u64, length: u64 },
}

pub struct Timeline {
    left: f64,
    width: f64,
    drag: Option<Drag>,
    drafts: [Option<String>; 3],
    invalid: [bool; 3],
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            left: 0.,
            width: 1.,
            drag: None,
            drafts: Default::default(),
            invalid: [false; 3],
        }
    }
}

impl Timeline {
    pub fn invalid(&self) -> bool {
        self.invalid.iter().any(|&v| v)
    }

    fn zoom(&mut self, anchor: f64, factor: f64) {
        let next = (self.width * factor).clamp(0.05, 1.);
        self.left = (self.left + anchor * (self.width - next)).clamp(0., 1. - next);
        self.width = next;
    }

    fn sample(&self, total: u64, x: f32, rect: Rect) -> u64 {
        let k = ((x - rect.left()) / rect.width()).clamp(0., 1.);
        ((self.left + f64::from(k) * self.width) * total as f64).round() as u64
    }

    fn x(&self, total: u64, sample: u64, rect: Rect) -> f32 {
        let t = (sample as f64 / total as f64 - self.left) / self.width;
        rect.left() + rect.width() * t as f32
    }

    fn hit(&self, rect: Rect, range: &Range<u64>, total: u64, x: f32) -> Drag {
        let l = self.x(total, range.start, rect);
        let r = self.x(total, range.end, rect);
        if x < l + 12. || x > r - 12. {
            if (x - l).abs() <= (x - r).abs() {
                Drag::In
            } else {
                Drag::Out
            }
        } else if range.start == 0 && range.end == total {
            Drag::Select(self.sample(total, x, rect))
        } else {
            Drag::Move {
                offset: self.sample(total, x, rect).saturating_sub(range.start),
                length: range.end - range.start,
            }
        }
    }

    fn apply(&self, range: &mut Range<u64>, total: u64, sample: u64) {
        match self.drag {
            Some(Drag::Select(anchor)) => {
                let start = sample.min(anchor).min(total - 1);
                *range = start..sample.max(anchor).max(start + 1);
            }
            Some(Drag::In) => range.start = sample.min(range.end - 1),
            Some(Drag::Out) => range.end = sample.clamp(range.start + 1, total),
            Some(Drag::Move { offset, length }) => {
                let start = sample.saturating_sub(offset).min(total - length);
                *range = start..start + length;
            }
            None => {}
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        task: &mut Task,
        siblings: &[Range<u64>],
        lang: Lang,
        percent: usize,
    ) {
        let rate = task.info().sample_rate;
        let total = task.info().duration_samples;
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.strong(lang.t("保留片段", "Selection"));
                let r = &task.edit.span;
                tag(ui, clock(r.end - r.start, rate));
                right(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if ui.button(lang.t("全选", "Select all")).clicked() {
                        task.edit.span = 0..total;
                        *self = Self::default();
                    }
                    ui.add_space(4.);
                    if ui.button("+").clicked() {
                        self.zoom(0.5, 0.6);
                    }
                    if ui.button(lang.t("全览", "Fit")).clicked() {
                        self.zoom(0.5, 20.);
                    }
                    if ui.button("−").clicked() {
                        self.zoom(0.5, 1.6);
                    }
                });
            });
            self.canvas(ui, task, siblings, lang, percent);
            if self.width < 1. {
                ui.horizontal(|ui| {
                    ui.label(label(lang.t("平移", "Pan")));
                    ui.spacing_mut().slider_width = (ui.available_width() - 75.).max(100.);
                    ui.add(
                        egui::Slider::new(&mut self.left, 0.0..=1.0 - self.width)
                            .show_value(false)
                            .smart_aim(false),
                    );
                    ui.label(mono(format!("{:.1}×", 1. / self.width)));
                });
            }
            ui.columns(3, |cols| {
                for (i, col) in cols.iter_mut().enumerate() {
                    col.spacing_mut().item_spacing.y = 3.;
                    let title = [
                        lang.t("开始时间", "Start"),
                        lang.t("结束时间", "End"),
                        lang.t("片段时长", "Duration"),
                    ][i];
                    col.label(label(title));
                    self.time_field(col, i, &mut task.edit.span, total, rate, lang);
                }
            });
            if self.invalid() {
                ui.colored_label(
                    WARNING,
                    lang.t(
                        "时间超出音轨或格式有误，请修改或按 Esc 恢复。",
                        "Invalid time or range. Correct the value or press Esc to revert.",
                    ),
                );
            }
        });
    }

    fn time_field(
        &mut self,
        ui: &mut Ui,
        i: usize,
        span: &mut Range<u64>,
        total: u64,
        rate: u32,
        lang: Lang,
    ) {
        let sample = [span.start, span.end, span.end - span.start][i];
        let mut text = self.drafts[i]
            .clone()
            .unwrap_or_else(|| clock(sample, rate));
        let response = ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt(("time", i))
                    .font(FontId::monospace(14.))
                    .margin(egui::Margin::symmetric(8, 6))
                    .desired_width(f32::INFINITY),
            )
            .on_hover_text(format!(
                "#{sample}   ·   {}",
                lang.t(
                    "秒、分:秒、时:分:秒 或 #采样数",
                    "seconds, m:ss, h:mm:ss or #samples"
                )
            ));
        if response.changed() {
            self.drafts[i] = Some(text);
        }
        if response.lost_focus() {
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.drafts[i] = None;
                self.invalid[i] = false;
                return;
            }
            let Some(raw) = self.drafts[i].as_ref() else {
                return;
            };
            let next = match (i, parse_clock(raw, rate)) {
                (0, Some(s)) if s < span.end => Some(s..span.end),
                (1, Some(e)) if e > span.start && e <= total => Some(span.start..e),
                (2, Some(len)) if len > 0 && len <= total - span.start => {
                    Some(span.start..span.start + len)
                }
                _ => None,
            };
            if let Some(next) = next {
                *span = next;
                self.drafts[i] = None;
                self.invalid[i] = false;
            } else {
                self.invalid[i] = true;
            }
        }
    }

    fn canvas(
        &mut self,
        ui: &mut Ui,
        task: &mut Task,
        siblings: &[Range<u64>],
        lang: Lang,
        percent: usize,
    ) {
        let total = task.info().duration_samples;
        let rate = task.info().sample_rate;
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 152.), Sense::click_and_drag());
        let area = rect.shrink(1.);
        let wave = area.with_min_y(area.top() + 26.);
        let pos = response.hover_pos();
        if let Some(p) = pos {
            let scroll = ui.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta));
            let anchor = ((p.x - area.left()) / area.width()).clamp(0., 1.);
            if scroll.y != 0. {
                self.zoom(f64::from(anchor), (-f64::from(scroll.y) * 0.008).exp());
            }
            self.left = (self.left - self.width * f64::from(scroll.x / area.width()))
                .clamp(0., 1. - self.width);
            let hit = self
                .drag
                .unwrap_or_else(|| self.hit(area, &task.edit.span, total, p.x));
            ui.ctx().set_cursor_icon(match hit {
                Drag::Move { .. } if self.drag.is_some() => CursorIcon::Grabbing,
                Drag::Move { .. } => CursorIcon::Grab,
                Drag::Select(_) => CursorIcon::Crosshair,
                _ => CursorIcon::ResizeHorizontal,
            });
        }
        if response.drag_started() || response.clicked() {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos());
            if let Some(p) = origin {
                let point = self.sample(total, p.x, area);
                if response.drag_started() {
                    self.drag = Some(if ui.input(|i| i.modifiers.shift) {
                        Drag::Select(point)
                    } else {
                        self.hit(area, &task.edit.span, total, p.x)
                    });
                } else if point < task.edit.span.start || point > task.edit.span.end {
                    self.drag = Some(self.hit(area, &task.edit.span, total, p.x));
                }
                if self.drag.is_some() {
                    self.invalid = [false; 3];
                    self.drafts = Default::default();
                }
            }
        }
        if (response.dragged() || response.clicked() || response.drag_stopped())
            && let Some(p) = response.interact_pointer_pos()
        {
            self.apply(&mut task.edit.span, total, self.sample(total, p.x, area));
        }
        if response.clicked() || response.drag_stopped() {
            self.drag = None;
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0., STAGE);
        painter.rect_filled(wave, 0., SURFACE);
        let x = |sample| self.x(total, sample, area);
        let span = &task.edit.span;
        let (left, right) = (x(span.start), x(span.end));
        let region = |a: f32, b: f32| {
            Rect::from_min_max(
                pos2(a.max(wave.left()), wave.top()),
                pos2(b.min(wave.right()), wave.bottom()),
            )
        };
        self.ruler(&painter, area, total, rate);
        for sib in siblings {
            let r = region(x(sib.start), x(sib.end));
            if r.is_positive() {
                painter.rect_filled(r, 0., SAGE);
                painter.hline(
                    r.x_range(),
                    r.bottom() - 2.,
                    Stroke::new(3., Color32::from_rgb(149, 174, 149)),
                );
            }
        }
        let selected = region(left, right);
        if selected.is_positive() {
            painter.rect_filled(
                selected,
                0.,
                Color32::from_rgba_unmultiplied(206, 122, 59, 20),
            );
        }
        let mid = wave.center().y;
        painter.hline(wave.x_range(), mid, Stroke::new(1., BORDER));
        match task.media.waves[task.edit.track].get() {
            Some(Ok(peaks)) => {
                let bars = (wave.width() / 3.5).round().max(1.) as usize;
                let dx = wave.width() / bars as f32;
                let max = peaks.peak(0, total).max(1e-8);
                for i in 0..bars {
                    let bx = wave.left() + i as f32 * dx;
                    let a = self.sample(total, bx, area).min(total - 1);
                    let b = self.sample(total, bx + dx, area).max(a + 1);
                    let height = (peaks.peak(a, b) / max).sqrt() * (wave.height() - 28.);
                    let inside = (left..right).contains(&(bx + dx * 0.5));
                    let color = if inside {
                        Color32::from_rgb(218, 151, 98)
                    } else {
                        Color32::from_rgb(216, 205, 187)
                    };
                    painter.rect_filled(
                        Rect::from_center_size(
                            pos2(bx + dx / 2., mid),
                            vec2(dx - 1., height.max(1.)),
                        ),
                        0.,
                        color,
                    );
                }
            }
            other => {
                let message = if let Some(Err(e)) = other {
                    response.clone().on_hover_text(e);
                    lang.t(
                        "波形不可用，仍可拖动选区",
                        "Waveform unavailable · drag to trim",
                    )
                    .to_string()
                } else {
                    format!(
                        "{}  {percent}%",
                        lang.t("正在分析波形", "Analyzing waveform")
                    )
                };
                painter.text(
                    pos2(wave.center().x, mid - 16.),
                    Align2::CENTER_CENTER,
                    message,
                    FontId::proportional(13.),
                    LABEL,
                );
            }
        }
        if selected.is_positive() {
            for y in [wave.top() + 1., wave.bottom() - 1.] {
                painter.hline(selected.x_range(), y, Stroke::new(2., ACCENT));
            }
        }
        for (x, side) in [(left, 1.), (right, -1.)] {
            if !wave.x_range().contains(x) {
                continue;
            }
            let center = x + side * 5.;
            painter.rect_filled(
                Rect::from_center_size(pos2(center, mid), vec2(10., wave.height())),
                0.,
                ACCENT,
            );
            painter.vline(center, (mid - 12.)..=(mid + 12.), Stroke::new(2., SURFACE));
        }
        if let Some(p) = pos.or_else(|| response.interact_pointer_pos()) {
            painter.vline(
                p.x,
                wave.y_range(),
                Stroke::new(1., INK.gamma_multiply(0.5)),
            );
            let text = clock(self.sample(total, p.x, area), rate);
            let width = text.len() as f32 * 7.5 + 14.;
            let tx = (p.x + 9.).min(area.right() - width);
            let tip = Rect::from_min_size(pos2(tx, wave.top() + 6.), vec2(width, 23.));
            painter.rect_filled(tip, 0., INK);
            painter.text(
                tip.center(),
                Align2::CENTER_CENTER,
                text,
                FontId::monospace(12.),
                SURFACE,
            );
        }
        painter.rect_stroke(rect, 0., Stroke::new(1., BORDER), StrokeKind::Inside);
    }

    fn ruler(&self, p: &egui::Painter, rect: Rect, total: u64, rate: u32) {
        let seconds = total as f64 / f64::from(rate);
        let target = seconds * self.width / f64::from((rect.width() / 86.).max(2.));
        let step = [
            0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1., 2., 5., 10., 15., 30., 60.,
            120., 300., 600., 900., 1800., 3600.,
        ]
        .into_iter()
        .find(|s| *s >= target)
        .unwrap_or_else(|| (target / 3600.).ceil() * 3600.);
        let mut t = (seconds * self.left / step).floor() * step;
        while t <= seconds * (self.left + self.width) {
            let sample = (t * f64::from(rate)).round() as u64;
            let x = self.x(total, sample, rect);
            if x >= rect.left() && x <= rect.right() {
                p.vline(
                    x,
                    (rect.top() + 20.)..=(rect.top() + 26.),
                    Stroke::new(1., RULE),
                );
                let tc = clock(sample, rate);
                let text = if step >= 1. { &tc[..tc.len() - 4] } else { &tc };
                if x + text.len() as f32 * 7. + 4. < rect.right() {
                    p.text(
                        pos2(x + 4., rect.top() + 12.),
                        Align2::LEFT_CENTER,
                        text,
                        FontId::monospace(11.5),
                        LABEL,
                    );
                }
            }
            t += step;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_follows_pointer_and_drag_preserves_duration() {
        let mut timeline = Timeline::default();
        let rect = Rect::from_min_size(pos2(10., 10.), vec2(800., 150.));
        let mut selection = 0..8000;
        timeline.drag = Some(timeline.hit(rect, &selection, 8000, 610.));
        timeline.apply(&mut selection, 8000, 2000);
        assert_eq!(selection, 2000..6000);
        timeline.drag = Some(timeline.hit(rect, &selection, 8000, 410.));
        timeline.apply(&mut selection, 8000, 5000);
        assert_eq!(selection, 3000..7000);
        timeline.apply(&mut selection, 8000, 0);
        assert_eq!(selection, 0..4000);
        timeline.drag = Some(timeline.hit(rect, &selection, 8000, 410.));
        timeline.apply(&mut selection, 8000, 0);
        assert_eq!(selection, 0..1);
        timeline.zoom(0.25, 0.25);
        assert_eq!(timeline.sample(8000, 210., rect), 2000);
        timeline.zoom(0.75, 100.);
        assert_eq!(timeline.left, 0.);
        assert_eq!(timeline.width, 1.);
    }
}
