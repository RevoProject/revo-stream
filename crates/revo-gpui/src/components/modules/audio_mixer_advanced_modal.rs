use revo_core::service::{AudioOptions, SYNC_RANGE_MS};

use gpui::{div, prelude::*, px, Context, IntoElement, Render, SharedString, Window};

use crate::{
    components::{
        modal_shell::{modal_shell_with_body, ModalConfig, ModalSize},
        slider::Slider,
    },
    theme::RevoTheme,
};

use super::audio_mixer::MixerEvent;

pub const TRACK_IDS: [&str; 6] = ["1", "2", "3", "4", "5", "6"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Monitoring {
    Off,
    MonitorOnly,
    On,
}

impl Monitoring {
    pub fn value(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::MonitorOnly => "monitor_only",
            Self::On => "on",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::MonitorOnly => "Monitor only (silent output)",
            Self::On => "On",
        }
    }

    pub fn all() -> [Monitoring; 3] {
        [Self::Off, Self::MonitorOnly, Self::On]
    }

    pub fn from_value(value: &str) -> Option<Self> {
        Monitoring::all()
            .iter()
            .find(|candidate| candidate.value() == value)
            .copied()
    }
}

/// The balance as the caption beside its slider.
pub fn balance_label(pan: i32) -> String {
    match clamp_balance_pan(pan) {
        0 => "Center".to_string(),
        pan if pan < 0 => format!("L {}", -pan),
        pan => format!("R {pan}"),
    }
}

pub fn clamp_balance_pan(pan: i32) -> i32 {
    pan.clamp(-100, 100)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvancedDraft {
    pub monitoring: Monitoring,
    pub balance_left: i32,
    pub balance_right: i32,
    pub tracks: Vec<String>,
    /// Delay of the sound; below zero it comes earlier.
    pub sync_ms: i32,
}

impl From<&AudioOptions> for AdvancedDraft {
    fn from(options: &AudioOptions) -> Self {
        let mut draft = Self {
            monitoring: match options.monitoring {
                0 => Monitoring::Off,
                1 => Monitoring::MonitorOnly,
                _ => Monitoring::On,
            },
            tracks: options.tracks.iter().map(u8::to_string).collect(),
            sync_ms: options.sync_ms,
            ..Self::default()
        };
        draft.set_balance_pan(options.balance_pan);
        draft
    }
}

impl Default for AdvancedDraft {
    fn default() -> Self {
        Self {
            monitoring: Monitoring::Off,
            balance_left: 100,
            balance_right: 100,
            tracks: vec!["1".into(), "2".into()],
            sync_ms: 0,
        }
    }
}

impl AdvancedDraft {
    pub fn balance_pan(&self) -> i32 {
        let left = clamp_balance_pan(self.balance_left).max(0);
        let right = clamp_balance_pan(self.balance_right).max(0);
        if right >= left {
            100 - left
        } else {
            -(100 - right)
        }
    }

    pub fn set_balance_pan(&mut self, pan: i32) {
        let pan = clamp_balance_pan(pan);
        if pan >= 0 {
            self.balance_left = 100 - pan;
            self.balance_right = 100;
        } else {
            self.balance_left = 100;
            self.balance_right = 100 + pan;
        }
    }

    pub fn toggle_track(&mut self, track: &str) {
        let mut tracks = if self.tracks.iter().any(|candidate| candidate == track) {
            self.tracks
                .iter()
                .filter(|candidate| candidate.as_str() != track)
                .cloned()
                .collect::<Vec<String>>()
        } else {
            let mut tracks = self.tracks.clone();
            tracks.push(track.to_owned());
            tracks
        };
        tracks.sort_by_key(|candidate| candidate.parse::<u32>().unwrap_or(u32::MAX));
        if tracks.is_empty() {
            tracks.push(track.to_owned());
        }
        self.tracks = tracks;
    }

    pub fn set_monitoring(&mut self, monitoring: Monitoring) {
        self.monitoring = monitoring;
    }
}

pub struct AudioMixerAdvancedModal {
    pub open_id: Option<String>,
    pub source_name: String,
    pub draft: Option<AdvancedDraft>,
    initial: Option<AdvancedDraft>,
    pub theme: RevoTheme,
}

impl AudioMixerAdvancedModal {
    pub fn new(theme: RevoTheme) -> Self {
        Self {
            open_id: None,
            source_name: String::new(),
            draft: None,
            initial: None,
            theme,
        }
    }

    pub fn open(
        &mut self,
        source_id: impl Into<String>,
        source_name: impl Into<String>,
        draft: AdvancedDraft,
    ) {
        self.open_id = Some(source_id.into());
        self.source_name = source_name.into();
        self.initial = Some(draft.clone());
        self.draft = Some(draft);
    }

    pub fn close(&mut self) {
        self.open_id = None;
        self.source_name.clear();
        self.initial = None;
        self.draft = None;
    }

    pub fn is_dirty(&self) -> bool {
        match (&self.draft, &self.initial) {
            (Some(draft), Some(initial)) => draft != initial,
            _ => false,
        }
    }

    pub fn set_monitoring(&mut self, monitoring: Monitoring) {
        if let Some(draft) = self.draft.as_mut() {
            draft.set_monitoring(monitoring);
        }
    }

    pub fn set_balance_pan(&mut self, pan: i32) {
        if let Some(draft) = self.draft.as_mut() {
            draft.set_balance_pan(pan);
        }
    }

    pub fn shift_sync(&mut self, by: i32) {
        if let Some(draft) = self.draft.as_mut() {
            let (shortest, longest) = SYNC_RANGE_MS;
            draft.sync_ms = (draft.sync_ms + by).clamp(shortest, longest);
        }
    }

    pub fn toggle_track(&mut self, track: &str) {
        if let Some(draft) = self.draft.as_mut() {
            draft.toggle_track(track);
        }
    }

    pub fn confirm(&mut self) -> Option<MixerEvent> {
        self.draft.as_ref()?;
        let id = self.open_id.take()?;
        let draft = self.draft.take()?;
        self.initial = None;
        Some(MixerEvent::AdvancedConfirmed { id, draft })
    }

    pub fn cancel(&mut self) -> Option<MixerEvent> {
        self.open_id.as_ref()?;
        self.close();
        Some(MixerEvent::AdvancedCancelled)
    }
}

impl gpui::EventEmitter<MixerEvent> for AudioMixerAdvancedModal {}

impl Render for AudioMixerAdvancedModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.open_id.is_none() || self.draft.is_none() {
            return div();
        }
        let draft = self.draft.clone().expect("draft present");
        let theme = self.theme;

        // Svelte layout: labeled rows — `audio-mixer-row-label` on the left,
        // the control on the right.
        let row = |label: &'static str, control: gpui::AnyElement, theme: RevoTheme| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_color(theme.text_secondary)
                        .text_size(crate::theme::text_px(11.))
                        .child(label),
                )
                .child(control)
        };

        // Monitoring: a select; the list opens at the pointer like every
        // other dropdown.
        let monitoring = draft.monitoring;
        let monitoring_control = div()
            .id("advanced-monitoring")
            .cursor_pointer()
            .min_w(px(200.))
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border_strong)
            .bg(theme.surface_elevated)
            .text_color(theme.text)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .child(SharedString::from(monitoring.label().to_string()))
            .child(crate::components::icon::icon(
                theme.text_muted,
                "chevron-down",
                12.,
            ))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(MixerEvent::OpenMonitoringList {
                        current: monitoring.value().to_string(),
                        position: (f32::from(event.position.x), f32::from(event.position.y)),
                    });
                }),
            );

        // L/R balance: -100 (all left) to 100 (all right); a press on the
        // caption puts it back in the middle.
        let pan = draft.balance_pan();
        let this = cx.entity().downgrade();
        let balance_control =
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .flex_1()
                .child(
                    Slider::new("advanced-balance", f64::from(pan), (-100., 100.), 1., theme)
                        .render(window, cx, move |next, _, _, cx| {
                            this.update(cx, |this, cx| {
                                this.set_balance_pan(next.round() as i32);
                                cx.notify();
                            })
                            .ok();
                        }),
                )
                .child(
                    div()
                        .id("advanced-balance-center")
                        .cursor_pointer()
                        .w(px(64.))
                        .flex_none()
                        .text_align(gpui::TextAlign::Right)
                        .text_color(theme.text)
                        .child(SharedString::from(balance_label(pan)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_balance_pan(0);
                            cx.notify();
                        })),
                );

        // The delay, in steps; a press on the number takes it away.
        let step = |by: i32| {
            div()
                .id(("advanced-sync", (by + 1000) as usize))
                .cursor_pointer()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(theme.surface_active)
                .text_color(theme.text)
                .child(SharedString::from(format!("{by:+}")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.shift_sync(by);
                    cx.notify();
                }))
        };
        let sync_control = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .children([-100, -10, -1].map(step))
            .child(
                div()
                    .id("advanced-sync-none")
                    .cursor_pointer()
                    .w(px(76.))
                    .flex_none()
                    .text_center()
                    .text_color(theme.text)
                    .child(SharedString::from(format!("{} ms", draft.sync_ms)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(draft) = this.draft.as_mut() {
                            draft.sync_ms = 0;
                        }
                        cx.notify();
                    })),
            )
            .children([1, 10, 100].map(step));

        // Tracks: one compact horizontal chip row instead of six stacked
        // full-width buttons.
        let mut track_chips = div().flex().flex_row().flex_wrap().gap_1();
        for track in TRACK_IDS {
            let active = draft.tracks.iter().any(|candidate| candidate == track);
            track_chips = track_chips.child(
                div()
                    .id(SharedString::from(format!("advanced-track-{track}")))
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if active {
                        theme.accent_line()
                    } else {
                        theme.border
                    })
                    .bg(if active {
                        theme.accent
                    } else {
                        theme.surface_active
                    })
                    .text_color(if active { theme.on_accent } else { theme.text })
                    .child(format!("Track {track}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_track(track);
                        cx.notify();
                    })),
            );
        }

        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_color(theme.text_secondary)
                    .text_size(crate::theme::text_px(11.))
                    .child(SharedString::from(self.source_name.clone())),
            )
            .child(row(
                "Monitoring",
                monitoring_control.into_any_element(),
                theme,
            ))
            .child(row(
                "L/R Balance",
                balance_control.into_any_element(),
                theme,
            ))
            .child(row("Sync offset", sync_control.into_any_element(), theme))
            .child(row("Tracks", track_chips.into_any_element(), theme));

        let footer = div()
            .flex()
            .flex_row()
            .justify_end()
            .gap_2()
            .p_3()
            .child(
                div()
                    .id("advanced-cancel")
                    .cursor_pointer()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(theme.surface_active)
                    .text_color(theme.text)
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(event) = this.cancel() {
                            cx.emit(event);
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("advanced-confirm")
                    .cursor_pointer()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
                    .child(if self.is_dirty() { "Confirm" } else { "Close" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(event) = this.confirm() {
                            cx.emit(event);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element();

        modal_shell_with_body(
            &ModalConfig {
                show_close: false,
                ..ModalConfig::standard("Advanced Audio Properties", ModalSize::Medium)
            },
            theme,
            body,
            Some(footer),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balance_pan_round_trips_through_left_right_fields() {
        let mut draft = AdvancedDraft::default();
        draft.set_balance_pan(40);
        assert_eq!(draft.balance_left, 60);
        assert_eq!(draft.balance_right, 100);
        assert_eq!(draft.balance_pan(), 40);

        draft.set_balance_pan(-30);
        assert_eq!(draft.balance_left, 100);
        assert_eq!(draft.balance_right, 70);
        assert_eq!(draft.balance_pan(), -30);

        draft.set_balance_pan(500);
        assert_eq!(draft.balance_pan(), 100);
        draft.set_balance_pan(-500);
        assert_eq!(draft.balance_pan(), -100);
    }

    #[test]
    fn the_dialog_shows_what_the_engine_has() {
        let options = AudioOptions {
            monitoring: 2,
            balance_pan: -30,
            tracks: vec![1, 4],
            sync_ms: 120,
        };
        let draft = AdvancedDraft::from(&options);
        assert_eq!(draft.monitoring, Monitoring::On);
        assert_eq!(draft.balance_pan(), -30);
        assert_eq!(draft.tracks, ["1", "4"]);
        assert_eq!(draft.sync_ms, 120);

        let mut modal = AudioMixerAdvancedModal::new(RevoTheme::future());
        modal.open("mic", "Mic", draft);
        modal.shift_sync(-2000);
        assert_eq!(modal.draft.as_ref().unwrap().sync_ms, -950);
    }

    #[test]
    fn balance_is_captioned_by_side() {
        assert_eq!(balance_label(0), "Center");
        assert_eq!(balance_label(-30), "L 30");
        assert_eq!(balance_label(100), "R 100");
        assert_eq!(balance_label(900), "R 100");
    }

    #[test]
    fn track_toggle_never_leaves_an_empty_set() {
        let mut draft = AdvancedDraft {
            tracks: vec!["1".into()],
            ..AdvancedDraft::default()
        };
        draft.toggle_track("2");
        assert_eq!(draft.tracks, ["1".to_string(), "2".to_string()]);
        draft.toggle_track("1");
        draft.toggle_track("2");
        assert_eq!(draft.tracks, ["2".to_string()]);
        assert_eq!(draft.tracks.len(), 1);
        draft.toggle_track("5");
        assert_eq!(draft.tracks, ["2".to_string(), "5".to_string()]);
    }

    #[test]
    fn confirm_emits_only_for_an_open_source_and_closes() {
        let mut modal = AudioMixerAdvancedModal {
            open_id: None,
            source_name: String::new(),
            draft: None,
            initial: None,
            theme: RevoTheme::future(),
        };
        assert_eq!(modal.confirm(), None);

        modal.open("camera", "Camera", AdvancedDraft::default());
        assert!(!modal.is_dirty());
        modal.set_balance_pan(25);
        assert!(modal.is_dirty());
        assert_eq!(
            modal.confirm(),
            Some(MixerEvent::AdvancedConfirmed {
                id: "camera".into(),
                draft: AdvancedDraft {
                    balance_left: 75,
                    ..AdvancedDraft::default()
                }
            })
        );
        assert!(modal.open_id.is_none());

        modal.open("camera", "Camera", AdvancedDraft::default());
        assert_eq!(modal.cancel(), Some(MixerEvent::AdvancedCancelled));
        assert!(!modal.is_dirty());
    }

    #[test]
    fn monitoring_values_match_mapped_svelte_options() {
        let labels: Vec<&str> = Monitoring::all().iter().map(|m| m.label()).collect();
        assert_eq!(labels, ["Off", "Monitor only (silent output)", "On"]);
        assert_eq!(
            Monitoring::from_value("monitor_only"),
            Some(Monitoring::MonitorOnly)
        );
        assert_eq!(Monitoring::from_value("bogus"), None);
    }
}
