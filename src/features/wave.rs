//! UI for "Wave": the Home card, the mood/color tuning sheet and feedback actions.

use dioxus::prelude::*;

use crate::i18n::{t, t_args};
use crate::player::wave::{self, WaveMood, WAVE, WAVE_OPEN};
use crate::ui::{Button, ButtonSize, ButtonVariant, Dialog, DialogSize, Slider};

#[component]
fn MoodChip(mood: WaveMood, pressed: bool, onclick: EventHandler<()>) -> Element {
    let (tone, style) = if pressed {
        (
            "border-transparent text-ink",
            format!(
                "background:{};border-color:{}",
                mood.accent(),
                mood.accent()
            ),
        )
    } else {
        (
            "border border-line bg-surface-2 text-fg hover:bg-hover",
            String::new(),
        )
    };
    rsx! {
        button {
            r#type: "button",
            class: "inline-flex h-10 flex-none items-center gap-2 rounded-full px-4 text-sm font-semibold transition-colors duration-(--ow-dur-hover) {tone}",
            style: "{style}",
            "aria-pressed": "{pressed}",
            onclick: move |_| onclick.call(()),
            span {
                class: "h-3 w-3 flex-none rounded-full",
                style: "background:{mood.accent()}",
                "aria-hidden": "true",
            }
            "{t(mood.label_key())}"
        }
    }
}

/// Home card: one tap starts the saved wave; the tune button opens the sheet.
#[component]
pub fn WaveCard() -> Element {
    let view = WAVE();
    let mood = view.mood;
    let accent = mood.accent();
    let style = format!(
        "border-color:{accent}66; background:radial-gradient(120% 140% at 100% 0%, {accent}40 0%, transparent 55%), var(--ow-card);"
    );
    let active_label = t_args(
        "wave.active",
        &[("mood", &t(mood.label_key()))],
    );
    let start_mood = mood;
    let start_energy = view.energy;
    let start_familiarity = view.familiarity;
    rsx! {
        section { class: "mb-8", "aria-label": t("wave.title"),
            div {
                class: "relative overflow-hidden rounded-2xl border border-line p-5",
                style: "{style}",
                div { class: "flex flex-wrap items-center gap-4",
                    span {
                        class: "flex h-12 w-12 flex-none items-center justify-center rounded-full",
                        style: "background:{accent}; color:#0c0b0a;",
                        "aria-hidden": "true",
                        span { class: "h-3 w-3 rounded-full", style: "background:#0c0b0a; opacity:.75;" }
                    }
                    div { class: "min-w-[220px] flex-1",
                        div { class: "flex flex-wrap items-center gap-2",
                            p { class: "text-xs font-bold uppercase tracking-[0.14em] text-muted", {t("wave.badge")} }
                            if view.active {
                                span {
                                    class: "inline-flex items-center gap-1.5 rounded-full border border-line bg-surface-2 px-2.5 py-0.5 text-xs font-semibold text-fg",
                                    span { class: "h-2 w-2 rounded-full", style: "background:{accent}" }
                                    "{active_label}"
                                }
                            }
                        }
                        h2 { class: "ow-display mt-1 text-2xl font-extrabold text-fg", {t("wave.title")} }
                        p { class: "mt-1 text-sm text-muted", {t("wave.subtitle")} }
                    }
                    div { class: "flex flex-none flex-wrap items-center gap-2",
                        Button {
                            icon: "play",
                            loading: view.busy,
                            onclick: move |_| wave::start(start_mood, start_energy, start_familiarity),
                            {t("wave.start")}
                        }
                        Button {
                            variant: ButtonVariant::Secondary,
                            icon: "sliders-horizontal",
                            onclick: move |_| *WAVE_OPEN.write() = true,
                            {t("wave.tune")}
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn WaveSheet() -> Element {
    if !WAVE_OPEN() {
        return rsx! {};
    }
    rsx! { WaveSheetBody {} }
}

#[component]
fn WaveSheetBody() -> Element {
    let view = WAVE();
    let mut mood = use_signal(|| view.mood);
    let mut energy = use_signal(|| view.energy as f64);
    let mut familiarity = use_signal(|| view.familiarity as f64);
    let active = view.active;
    let close = move |_| *WAVE_OPEN.write() = false;
    let apply_active = active;
    let apply_mood = mood;
    let apply_energy = energy;
    let apply_familiarity = familiarity;
    let apply_label = if apply_active {
        t("wave.apply_now")
    } else {
        t("wave.start")
    };
    let accent = mood().accent();
    rsx! {
        Dialog {
            open: true,
            on_close: close,
            title: t("wave.title"),
            description: Some(t("wave.sheet_desc")),
            size: DialogSize::Md,
            footer: Some(rsx! {
                Button { variant: ButtonVariant::Ghost, onclick: move |_| *WAVE_OPEN.write() = false, {t("wave.close")} }
                Button {
                    variant: ButtonVariant::Primary,
                    icon: "play",
                    loading: view.busy,
                    onclick: move |_| {
                        let m = apply_mood();
                        let e = apply_energy().round().clamp(0.0, 100.0) as u8;
                        let f = apply_familiarity().round().clamp(0.0, 100.0) as u8;
                        *WAVE_OPEN.write() = false;
                        if apply_active {
                            wave::retune(m, e, f);
                        } else {
                            wave::start(m, e, f);
                        }
                    },
                    {apply_label}
                }
            }),
            div { class: "flex flex-col gap-5",
                div {
                    p { class: "text-sm font-semibold text-fg", {t("wave.mood")} }
                    div { class: "mt-2 flex flex-wrap gap-2",
                        for m in WaveMood::ALL {
                            MoodChip {
                                key: "{m.key()}",
                                mood: m,
                                pressed: mood() == m,
                                onclick: move |_| mood.set(m),
                            }
                        }
                    }
                }
                div {
                    div { class: "flex items-center justify-between text-sm",
                        span { class: "font-semibold text-fg", {t("wave.energy")} }
                        span { class: "tabular-nums text-muted", "{energy():.0}%" }
                    }
                    Slider {
                        value: energy(),
                        min: 0.0,
                        max: 100.0,
                        step: 5.0,
                        big_step: 25.0,
                        label: t("wave.energy"),
                        value_text: Some(format!("{:.0}%", energy())),
                        on_input: move |v| energy.set(v),
                    }
                    div { class: "flex justify-between text-xs text-muted",
                        span { {t("wave.energy_low")} }
                        span { {t("wave.energy_high")} }
                    }
                }
                div {
                    div { class: "flex items-center justify-between text-sm",
                        span { class: "font-semibold text-fg", {t("wave.familiarity")} }
                        span { class: "tabular-nums text-muted", "{familiarity():.0}%" }
                    }
                    Slider {
                        value: familiarity(),
                        min: 0.0,
                        max: 100.0,
                        step: 5.0,
                        big_step: 25.0,
                        label: t("wave.familiarity"),
                        value_text: Some(format!("{:.0}%", familiarity())),
                        on_input: move |v| familiarity.set(v),
                    }
                    div { class: "flex justify-between text-xs text-muted",
                        span { {t("wave.familiarity_low")} }
                        span { {t("wave.familiarity_high")} }
                    }
                }
                if active {
                    div { class: "rounded-lg border border-line bg-surface-2 p-4",
                        p { class: "text-sm font-semibold text-fg", {t("wave.feedback_title")} }
                        p { class: "mt-1 text-xs text-muted", {t("wave.feedback_hint")} }
                        div { class: "mt-3 flex flex-wrap gap-2",
                            Button {
                                variant: ButtonVariant::Secondary,
                                size: ButtonSize::Sm,
                                icon: "heart",
                                onclick: move |_| wave::like_current(),
                                {t("wave.more")}
                            }
                            Button {
                                variant: ButtonVariant::Secondary,
                                size: ButtonSize::Sm,
                                icon: "circle-x",
                                onclick: move |_| wave::less_current(),
                                {t("wave.less")}
                            }
                        }
                    }
                }
                div { class: "rounded-lg border border-line bg-surface-2 p-3",
                    p { class: "text-xs font-semibold text-fg", {t("wave.how_title")} }
                    p { class: "mt-1 text-xs leading-relaxed text-muted", {t("wave.how_text")} }
                }
                p { class: "text-xs text-muted", style: "color:{accent}; opacity:.95;", {t("wave.hint")} }
            }
        }
    }
}
