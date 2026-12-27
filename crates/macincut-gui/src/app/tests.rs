use super::*;
use crate::theme;
use egui::{Event, Pos2, RawInput, Rect, Shape, Vec2, vec2};
use std::{sync::atomic::AtomicBool, time::Instant};

struct Screen {
    ctx: egui::Context,
    size: Vec2,
    labels: Vec<(String, Rect, Rect)>,
}

impl Screen {
    fn new(size: Vec2) -> Self {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            size,
            labels: vec![],
        }
    }

    fn draw(&mut self, app: &mut App, events: Vec<Event>) {
        let out = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            },
            |ui| app.layout(ui),
        );
        self.labels = out
            .shapes
            .into_iter()
            .filter_map(|item| {
                if let Shape::Text(t) = item.shape {
                    Some((
                        t.galley.text().to_owned(),
                        t.visual_bounding_rect(),
                        item.clip_rect,
                    ))
                } else {
                    None
                }
            })
            .collect();
    }

    fn bounds(&self, key: &str) -> Rect {
        let (_, bounds, clip) = self
            .labels
            .iter()
            .find(|(s, ..)| s == key)
            .unwrap_or_else(|| panic!("missing {key} in {:?}", self.labels));
        assert!(
            clip.expand(2.).contains_rect(*bounds),
            "clipped {key} {bounds:?} {clip:?}"
        );
        *bounds
    }

    fn pointer(&mut self, app: &mut App, pos: Pos2, pressed: bool) {
        self.draw(
            app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }

    fn click(&mut self, app: &mut App, key: &str) {
        self.draw(app, vec![]);
        let pos = self.bounds(key).center();
        self.pointer(app, pos, true);
        self.pointer(app, pos, false);
        self.draw(app, vec![]);
    }
}

fn loaded() -> App {
    let mut app = App::new(Vec::new());
    let path = PathBuf::from("../macincut-core/tests/fixtures/moving.mp4");
    app.import(Media::load(&path, &AtomicBool::new(false)).unwrap());
    app
}

#[test]
fn window_geometry_and_locale() {
    let mut screen = Screen::new(vec2(1080., 710.));
    let mut app = loaded();
    app.segment();
    for size in [vec2(1080., 710.), vec2(936., 600.), vec2(1450., 850.)] {
        screen.size = size;
        for chinese in [true, false] {
            let l = Lang(chinese);
            app.lang = l;
            app.folder = Some(PathBuf::from(
                "/a/very/long/output/folder/with many characters/and unicode/原声",
            ));
            for _ in 0..3 {
                screen.draw(&mut app, vec![]);
            }
            let head = screen.bounds("MacinCut");
            let queue = screen.bounds(l.t("待裁切队列", "Clip queue"));
            let done = screen.bounds(l.t("批量裁切并保存  (2)", "Export clips  (2)"));
            let time = screen.bounds(l.t("开始时间", "Start"));
            let format = screen.bounds(l.t("导出格式", "Export format"));
            let select = screen.bounds(l.t("全选", "Select all"));
            let copy = screen.bounds(l.t("同步起止时间", "Copy range"));
            let mode = screen.bounds(l.t("帧对齐", "Frame aligned"));
            assert!(
                head.bottom() < queue.top()
                    && select.bottom() < time.top()
                    && time.bottom() < format.top()
                    && mode.bottom() < done.top()
            );
            assert!(copy.right() < time.left() && format.right() < mode.left());
        }
    }
}

#[test]
fn import_edit_and_export_from_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![PathBuf::from(
        "../macincut-core/tests/fixtures/moving.mp4",
    )]);
    app.folder = Some(dir.path().to_owned());
    app.lang = Lang(false);
    let mut screen = Screen::new(vec2(1080., 710.));
    let start = Instant::now();
    while app.importing() || app.analysis.is_some() {
        app.poll(&screen.ctx);
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(3));
    }
    for _ in 0..3 {
        screen.draw(&mut app, vec![]);
    }
    screen.click(&mut app, "+ Add another clip");
    assert_eq!(app.tasks.len(), 2);
    screen.click(&mut app, ".ac4");
    assert_eq!(app.tasks[1].ext(), "ac4");
    screen.click(&mut app, "Copy format & mode");
    assert_eq!(app.tasks[0].ext(), "ac4");
    screen.click(&mut app, "Export clips  (2)");
    assert!(app.batch.is_some());
    while app.batch.is_some() {
        app.poll(&screen.ctx);
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(3));
    }
    screen.draw(&mut app, vec![]);
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    assert!(
        app.tasks
            .iter()
            .all(|t| matches!(t.status, Status::Done { .. }))
    );
    screen.click(&mut app, "Dismiss");
    screen.click(&mut app, "Clear");
    assert!(app.tasks.is_empty());
    screen.bounds("Drop audio files here");
}

#[test]
fn real_pointer_and_text_input_update_the_plan() {
    let mut app = loaded();
    app.lang = Lang(false);
    let mut screen = Screen::new(vec2(1080., 710.));
    for _ in 0..3 {
        screen.draw(&mut app, vec![]);
    }
    let start = screen.bounds("Start");
    let end = screen.bounds("End");
    let width = 3. * (end.left() - start.left());
    let point = |k| egui::pos2(start.left() + width * k, start.top() - 76.);
    screen.pointer(&mut app, point(0.2), true);
    screen.draw(&mut app, vec![Event::PointerMoved(point(0.6))]);
    screen.pointer(&mut app, point(0.6), false);
    let span = app.tasks[0].edit.span.clone();
    assert!(
        (3000..3500).contains(&span.start) && (9200..10200).contains(&span.end),
        "{span:?}"
    );
    let edit_start = |app: &mut App, screen: &mut Screen, text: &str| {
        let input = start.center() + vec2(0., 26.);
        screen.pointer(app, input, true);
        screen.pointer(app, input, false);
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        screen.draw(
            app,
            vec![
                key(egui::Key::A, egui::Modifiers::COMMAND),
                Event::Text(text.into()),
            ],
        );
        screen.draw(app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        screen.draw(app, vec![]);
    };
    edit_start(&mut app, &mut screen, "#3217");
    assert_eq!(
        app.tasks[0]
            .plan
            .as_ref()
            .unwrap()
            .summary()
            .requested
            .start,
        3217
    );
    edit_start(&mut app, &mut screen, "300");
    assert!(!app.ready());
    screen.click(&mut app, "Select all");
    assert!(app.ready());
    assert_eq!(app.tasks[0].edit.span, 0..16000);
}

#[test]
fn track_picker_uses_real_mp4_ids_and_small_window() {
    // As in core's explicit_track_selection_and_correct_offsets, duplicate
    // a synthetic track description, pointing both tracks to the same mdat.
    let mut bytes = include_bytes!("../../../macincut-core/tests/fixtures/moving.mp4").to_vec();
    let at = |name: &[u8; 4]| bytes.windows(4).position(|w| w == name).unwrap();
    let (moov, trak, tkhd, stco, mdat) = (
        at(b"moov") - 4,
        at(b"trak") - 4,
        at(b"tkhd"),
        at(b"stco"),
        at(b"mdat") - 4,
    );
    let new_offset = mdat + (mdat - trak);
    bytes[moov..moov + 4].copy_from_slice(&((new_offset - moov) as u32).to_be_bytes());
    bytes[stco + 12..stco + 16].copy_from_slice(&((new_offset + 8) as u32).to_be_bytes());
    let mut second = bytes[trak..mdat].to_vec();
    second[tkhd - trak + 16..tkhd - trak + 20].copy_from_slice(&7u32.to_be_bytes());
    bytes.splice(mdat..mdat, second);
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("long-track-name-for-multi-track-movies.m4a");
    std::fs::write(&path, bytes).unwrap();
    let mut app = App::new(vec![]);
    app.lang = Lang(false);
    app.import(Media::load(&path, &AtomicBool::new(false)).unwrap());
    let mut screen = Screen::new(vec2(936., 600.));
    let track = |id| format!("#{id} AC-4 A-JOC (und)");
    for _ in 0..3 {
        screen.draw(&mut app, vec![]);
    }
    screen.click(&mut app, &track(1));
    screen.click(&mut app, &track(7));
    assert_eq!(
        app.tasks[0]
            .plan
            .as_ref()
            .unwrap()
            .summary()
            .source
            .track_id,
        7
    );
    screen.click(&mut app, "+ Add another clip");
    assert_eq!(app.tasks[1].info().track_id, 7);
    screen.click(&mut app, "×");
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.active, 0);
}

#[test]
fn reports_alignment_shift_and_only_blocks_a_return_to_track_start() {
    let mut screen = Screen::new(vec2(1080., 710.));
    let mut app = App::new(vec![]);
    app.lang = Lang(true);
    for name in ["48000-2ch.ec3", "seek-history.ec3", "offset-flat7.ec3"] {
        let path = PathBuf::from("../macincut-core/tests/fixtures").join(name);
        app.import(Media::load(&path, &AtomicBool::new(false)).unwrap());
    }
    for (t, start) in app.tasks.iter_mut().zip([1536 + 960, 72 * 1536 + 23, 3072]) {
        t.edit.span.start = start;
        t.edit.mode = macincut_core::Mode::Aligned;
        t.changed();
    }
    assert!(!app.ready());
    for _ in 0..3 {
        screen.draw(&mut app, vec![]);
    }
    screen.bounds("提前 20 ms");
    screen.bounds("提前 2.176 s");
    screen.bounds("退至曲首 · 64 ms");
    assert!(
        screen
            .labels
            .iter()
            .any(|(s, ..)| s.contains("起点提前 20 ms"))
    );
    app.focus(2);
    screen.draw(&mut app, vec![]);
    assert!(
        screen
            .labels
            .iter()
            .any(|(s, ..)| s.contains("已阻止导出") && s.contains("会提前 64 ms"))
    );
    screen.click(&mut app, "全选");
    assert!(app.ready());
    app.focus(1);
    screen.draw(&mut app, vec![]);
    assert!(
        screen
            .labels
            .iter()
            .any(|(s, ..)| s.contains("起点提前 2.176 s"))
    );
}
