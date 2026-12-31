//! Diagnostics & bug reports: verbose-log toggle, local log paths and a one-field complaint
//! recorder that writes complaint + device/library/sync snapshot + recent logs to a text file.

use dioxus::prelude::*;

use super::rows::{Card, SectionTitle, ToggleRow};
use crate::backend::api;
use crate::i18n::{t, t_args};
use crate::ui::{toast_error, toast_success, Button, ButtonVariant};

#[component]
pub fn Diagnostics() -> Element {
    let mut complaint = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut last_path = use_signal(|| None::<String>);
    let mut debug_log = use_signal(crate::logging::debug_enabled);
    let log_path = crate::logging::log_dir()
        .map(|d| d.join(crate::logging::LOG_FILE).display().to_string())
        .unwrap_or_default();
    let reports_dir = api::data_dir().join(crate::diagnostics::REPORT_DIR);
    let can_save = !complaint().trim().is_empty() && !busy();
    let on_save = move |_| {
        let text = complaint();
        if text.trim().is_empty() {
            toast_error(t("diagnostics.need_text"));
            return;
        }
        busy.set(true);
        spawn(async move {
            let dir = api::data_dir();
            match crate::diagnostics::create_bug_report(&dir, &text).await {
                Ok(report) => {
                    let path = report.path.display().to_string();
                    last_path.set(Some(path.clone()));
                    complaint.set(String::new());
                    #[cfg(target_os = "android")]
                    {
                        if crate::diagnostics::export_report(&report).await {
                            toast_success(t("diagnostics.saved_external"));
                        } else {
                            toast_success(t_args("diagnostics.saved_local", &[("path", &path)]));
                        }
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        let _ = &report.file_name;
                        toast_success(t_args("diagnostics.saved_local", &[("path", &path)]));
                    }
                }
                Err(e) => toast_error(format!("{}: {e}", t("diagnostics.failed"))),
            }
            busy.set(false);
        });
    };
    let open_reports = move |_| {
        crate::platform::open::open_folder(&reports_dir);
    };
    rsx! {
        SectionTitle {
            title: t("settings.section.diagnostics"),
            intro: t("diagnostics.intro"),
            icon: "clipboard-paste",
        }
        Card {
            ToggleRow {
                label: t("diagnostics.debug_mode"),
                help: t("diagnostics.debug_mode.help"),
                checked: debug_log(),
                on_change: move |v| {
                    debug_log.set(v);
                    crate::logging::set_debug_enabled(v);
                },
            }
            div { class: "ow-row flex flex-wrap items-center gap-x-6 gap-y-2 border-b border-line px-3 py-[18px]",
                div { class: "min-w-[200px] flex-1",
                    div { class: "text-sm font-semibold text-fg", {t("diagnostics.log_file")} }
                    div { class: "mt-1 break-all font-mono text-xs text-muted", "{log_path}" }
                }
                div { class: "flex flex-none flex-wrap items-center justify-end gap-2",
                    if !cfg!(ow_mobile) {
                        Button {
                            variant: ButtonVariant::Secondary,
                            icon: "folder-open",
                            onclick: open_reports,
                            {t("diagnostics.open_folder")}
                        }
                    }
                }
            }
        }
        Card { class: "mt-5",
            div { class: "flex flex-col gap-2 px-3 py-4",
                label { class: "text-sm font-semibold text-fg", r#for: "ow-diag-complaint",
                    {t("diagnostics.complaint")}
                }
                p { class: "text-sm text-muted", {t("diagnostics.complaint.help")} }
                textarea {
                    id: "ow-diag-complaint",
                    class: "min-h-28 w-full resize-y rounded-lg border border-line-strong bg-surface-2 px-3 py-2 text-sm text-fg focus:outline-2 focus:outline-accent-text",
                    placeholder: t("diagnostics.complaint_placeholder"),
                    value: "{complaint}",
                    oninput: move |e| complaint.set(e.value()),
                }
                div { class: "flex flex-wrap items-center justify-end gap-2",
                    Button {
                        variant: ButtonVariant::Primary,
                        icon: "clipboard-paste",
                        loading: busy(),
                        disabled: !can_save,
                        onclick: on_save,
                        {t("diagnostics.save")}
                    }
                }
                if let Some(path) = last_path() {
                    p { class: "break-all text-xs text-muted",
                        {t_args("diagnostics.last", &[("path", &path)])}
                    }
                }
            }
        }
    }
}
