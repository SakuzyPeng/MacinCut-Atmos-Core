use crate::{
    app::App,
    model::{Container, Status, Task, bytes, clock, elapsed},
    theme::*,
};
use eframe::egui::{self, Align, FontId, Frame, Layout, RichText, Stroke, Ui, vec2};
use macincut_core::Mode;
use std::sync::Arc;

impl App {
    pub fn empty(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let area = ui.max_rect().shrink2(vec2(6., 8.));
        let frame = area.shrink2(vec2(0., ((area.height() - 310.) / 2.).max(0.)));
        let p = ui.painter();
        p.rect_filled(frame, 0., SURFACE);
        p.rect_stroke(
            frame,
            0.,
            egui::Stroke::new(1., BORDER),
            egui::StrokeKind::Inside,
        );
        ui.add_space((ui.available_height() / 2. - 91.).max(0.));
        ui.vertical_centered(|ui| {
            mark(ui, 42.);
            ui.add_space(10.);
            ui.label(
                RichText::new(l.t("将音频文件拖到这里", "Drop audio files here"))
                    .size(19.)
                    .strong(),
            );
            ui.label(label("M4A   /   MP4   /   AC4   /   EC3   /   EAC3"));
            ui.add_space(12.);
            if primary(ui, l.t("添加音频文件…", "Add audio files…"), true).clicked() {
                self.pick();
            }
            ui.add_space(3.);
            ui.label(label(l.t(
                "可一次添加多个文件，也可从同一文件裁出多个片段",
                "Add multiple files or cut several clips from one file.",
            )));
        });
    }

    pub fn editor(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let percent = self.wave_progress();
        let active = self.active;
        let task = &self.tasks[active];
        let media = task.media.clone();
        let mut add = false;
        let mut reveal = None;
        let mut segment = 1;
        let siblings: Vec<_> = self
            .tasks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                if active == i || !Arc::ptr_eq(&t.media, &media) {
                    return None;
                }
                segment += usize::from(i < active);
                // Sibling shading uses time, even when the sibling is on a different audio clock.
                let mut neighbor = t.edit.clone();
                neighbor.apply_time(t.edit.span.clone(), t.info().sample_rate, task.info());
                Some(neighbor.span)
            })
            .collect();
        let task = &mut self.tasks[active];
        let before = task.edit.clone();
        let before_name = task.stem.clone();
        let busy = self.batch.is_some();
        ui.push_id(task.id, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.;
                    ui.horizontal(|ui| {
                        let reserved = if media.tracks.len() > 1 { 340. } else { 172. };
                        let width = (ui.available_width() - reserved).max(125.);
                        ui.allocate_ui_with_layout(
                            vec2(width, 44.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 3.;
                                ui.add(
                                    egui::Label::new(mono(media.name()).size(15.).strong())
                                        .truncate(),
                                )
                                .on_hover_text(media.source.path().display().to_string());
                                let info = task.info();
                                let seg = if siblings.is_empty() {
                                    String::new()
                                } else {
                                    format!("{} {segment}  ·  ", l.t("片段", "Clip"))
                                };
                                let meta = format!(
                                    "{seg}{}  ·  {} kHz  ·  {}",
                                    info.profile,
                                    info.sample_rate as f64 / 1000.,
                                    clock(info.duration_samples, info.sample_rate)
                                );
                                ui.add(egui::Label::new(label(&meta)).truncate())
                                    .on_hover_text(meta);
                            },
                        );
                        right(ui, |ui| {
                            if busy {
                                ui.disable();
                            }
                            if ui
                                .button(l.t("＋ 从此文件再切一段", "+ Add another clip"))
                                .clicked()
                            {
                                add = true;
                            }
                            if media.tracks.len() > 1 {
                                let mut idx = task.edit.track;
                                let track_text = |i: usize| {
                                    let t = media.tracks[i].info();
                                    format!("#{} {} ({})", t.track_id, t.profile, t.language)
                                };
                                egui::ComboBox::from_id_salt("tracks")
                                    .width(160.)
                                    .truncate()
                                    .selected_text(track_text(idx))
                                    .show_ui(ui, |ui| {
                                        for i in 0..media.tracks.len() {
                                            ui.selectable_value(&mut idx, i, track_text(i));
                                        }
                                    });
                                if idx != task.edit.track {
                                    task.set_track(idx);
                                    self.timeline = Default::default();
                                }
                            }
                        });
                    });
                    ui.add_enabled_ui(!busy, |ui| {
                        self.timeline.show(ui, task, &siblings, l, percent);
                        output_options(ui, task, l);
                    });
                    if before != task.edit {
                        task.changed();
                        self.completed = None;
                    } else if task.stem != before_name {
                        task.status = Status::Pending;
                        self.completed = None;
                    }
                    if task.destination(None).is_err() {
                        ui.colored_label(
                            WARNING,
                            l.t(
                                "请输入有效的文件名，不能包含路径。",
                                "Enter a valid file name without a path.",
                            ),
                        );
                    }
                    match &task.status {
                        Status::Failed(error) => {
                            ui.colored_label(WARNING, error);
                        }
                        Status::Done { path, bytes: n } => {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    GREEN,
                                    format!("{}  ·  {}", l.t("已校验", "Verified"), bytes(*n)),
                                );
                                if ui
                                    .link(l.t("显示输出文件", "Show export"))
                                    .on_hover_text(path.display().to_string())
                                    .clicked()
                                {
                                    reveal = Some(path.clone());
                                }
                            });
                        }
                        _ => {}
                    }
                    report(ui, task, l, &mut self.details);
                });
        });
        if add {
            self.segment();
        }
        if let Some(path) = reveal {
            self.reveal(path);
        }
    }
}

fn output_options(ui: &mut Ui, task: &mut Task, l: Lang) {
    card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.columns(2, |columns| {
            let format = &mut columns[0];
            format.spacing_mut().item_spacing.y = 5.;
            format.label(label(l.t("导出格式", "Export format")));
            let raw = format!(".{}", Container::Raw.extension(task.info().codec));
            choices(
                format,
                &mut task.edit.container,
                &[
                    (Container::M4a, ".m4a", true),
                    (Container::Mp4, ".mp4", true),
                    (Container::Raw, &raw, true),
                ],
            );
            let method = &mut columns[1];
            method.spacing_mut().item_spacing.y = 5.;
            let mp4 = task.edit.container != Container::Raw;
            method.label(label(if mp4 {
                l.t("裁切方式", "Cut mode")
            } else {
                l.t(
                    "裁切方式 · 裸流仅支持帧对齐",
                    "Cut mode · Raw streams require alignment",
                )
            }));
            let mut mode = task.edit.effective_mode();
            choices(
                method,
                &mut mode,
                &[
                    (Mode::Exact, l.t("精确时间", "Exact time"), mp4),
                    (Mode::Aligned, l.t("帧对齐", "Frame aligned"), true),
                ],
            );
            if mp4 {
                task.edit.mode = mode;
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(label(l.t("输出文件名", "File name")));
            let width = (ui.available_width() - 122.).max(100.);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut task.stem)
                    .font(FontId::monospace(13.))
                    .desired_width(width)
                    .margin(egui::Margin::symmetric(8, 6)),
            );
            if edit.changed() {
                task.auto_name = false;
            }
            ui.label(mono(format!(".{}", task.ext())).color(LABEL));
            right(ui, |ui| {
                if ui
                    .add_enabled(!task.auto_name, egui::Button::new(l.t("自动", "Auto")))
                    .clicked()
                {
                    task.reset_name();
                }
            });
        });
    });
}

fn signed_clock(s: i64, rate: u32) -> String {
    format!(
        "{}{}",
        if s < 0 { "−" } else { "" },
        clock(s.unsigned_abs(), rate)
    )
}

fn report(ui: &mut Ui, task: &Task, l: Lang, details: &mut bool) {
    let plan = match &task.plan {
        Err(macincut_core::Error::AlignedToStart {
            requested,
            aligned,
            earlier_samples,
            sample_rate,
        }) => {
            let start = clock(*requested, *sample_rate);
            let delta = elapsed(*earlier_samples, *sample_rate);
            let actual = signed_clock(*aligned, *sample_rate);
            let message = if l.0 {
                format!(
                    "已阻止导出。{start} 只能退回曲首 {actual}，会提前 {delta}（{earlier_samples} 采样）。请调整入点或使用 M4A/MP4 精确时间。"
                )
            } else {
                format!(
                    "Export blocked. Aligning {start} would return to the beginning at {actual}, {delta} earlier ({earlier_samples} samples). Adjust the start or use Exact time with M4A/MP4."
                )
            };
            ui.colored_label(WARNING, message);
            return;
        }
        Err(e) => {
            ui.colored_label(WARNING, e.to_string());
            return;
        }
        Ok(plan) => plan,
    };
    let s = plan.summary();
    let rate = s.source.sample_rate;
    let interval = |span: macincut_core::Span| {
        format!(
            "{} – {}",
            signed_clock(span.start, rate),
            signed_clock(span.end, rate)
        )
    };
    if s.mode == Mode::Exact && (s.preroll_samples > 0 || s.postroll_samples > 0) {
        ui.label(
            RichText::new(format!(
                "{}  {}  ·  {}",
                l.t("实际复制", "Copied"),
                interval(s.copied),
                l.t(
                    "选区外音频仍可提取，分享前请确认。",
                    "Audio outside the selection remains recoverable."
                )
            ))
            .size(12.5)
            .color(WARNING),
        );
    } else if s.mode == Mode::Aligned && s.presentation != s.requested {
        let mut changes = vec![];
        for (samples, zh, en) in [
            (s.earlier_samples, "起点提前", "earlier at start"),
            (s.later_samples, "终点延后", "later at end"),
        ] {
            if samples > 0 {
                let amount = elapsed(samples, rate);
                changes.push(if l.0 {
                    format!("{zh} {amount}")
                } else {
                    format!("{amount} {en}")
                });
            }
        }
        let text = format!(
            "{}  {}  ·  {}",
            l.t("实际播放", "Playback"),
            interval(s.presentation),
            changes.join("  ·  ")
        );
        ui.label(RichText::new(text).size(12.5).strong().color(RUST))
            .on_hover_text(format!(
                "{}  −{} / +{}",
                l.t("采样", "Samples"),
                s.earlier_samples,
                s.later_samples
            ));
    }
    let title = format!(
        "{}  {}",
        if *details { "▾" } else { "▸" },
        l.t("技术详情", "Technical details")
    );
    if ui
        .add(egui::Button::new(label(title)).frame(false))
        .clicked()
    {
        *details = !*details;
    }
    if *details {
        Frame::NONE
            .fill(STAGE)
            .inner_margin(10)
            .stroke(Stroke::new(1., BORDER))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.;
                let rows = [
                    (
                        l.t("音轨", "Track"),
                        format!(
                            "#{}  ·  {}  ·  {} Hz  ·  {}",
                            s.source.track_id, s.source.profile, rate, s.source.language
                        ),
                    ),
                    (
                        l.t("选区采样", "Selection"),
                        format!("[{} .. {})", s.requested.start, s.requested.end),
                    ),
                    (l.t("实际复制", "Copied"), interval(s.copied)),
                    (l.t("实际播放", "Playback"), interval(s.presentation)),
                    (
                        l.t("预卷 / 预读", "Pre / post-roll"),
                        format!(
                            "{} / {} {}",
                            s.preroll_samples,
                            s.postroll_samples,
                            l.t("采样", "samples")
                        ),
                    ),
                    (
                        l.t("音频包 / 载荷", "Packets / payload"),
                        format!("{}  ·  {}", s.unit_count, bytes(task.payload)),
                    ),
                ];
                egui::Grid::new("technical")
                    .min_col_width(110.)
                    .show(ui, |ui| {
                        for (key, value) in rows {
                            ui.label(label(key));
                            ui.label(mono(value));
                            ui.end_row();
                        }
                    });
                if plan.needs_config() {
                    ui.label(label(l.t(
                        "裸流封装需要 macincut-runtime。",
                        "Raw stream wrapping requires macincut-runtime.",
                    )));
                }
                for warning in &s.warnings {
                    ui.label(label(warning).color(WARNING));
                }
            });
    }
}
