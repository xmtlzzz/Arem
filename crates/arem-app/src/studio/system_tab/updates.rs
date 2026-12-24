use super::*;
use crate::updater::{self, UpdateCheck};

impl StudioView {
    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(
            &self.system.update,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Launching { .. }
        ) {
            return;
        }
        self.system.update = UpdateState::Checking;
        cx.notify();
        let locale = self.locale(cx);
        let work = cx
            .background_executor()
            .spawn(async move { updater::check_for_updates() });
        cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.system.update = match result {
                    Ok(UpdateCheck::UpToDate) => UpdateState::UpToDate {
                        version: format!("v{}", updater::current_version()),
                    },
                    Ok(UpdateCheck::Available(update)) => UpdateState::Available(*update),
                    Err(err) => UpdateState::Error {
                        message: err.message(locale),
                    },
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        if self.draft_is_dirty(cx) {
            return;
        }
        let update = match &self.system.update {
            UpdateState::Available(update) if update.installer.is_some() => update.clone(),
            _ => return,
        };
        let version = format!("v{}", update.version);
        self.system.update = UpdateState::Downloading {
            version: version.clone(),
        };
        cx.notify();
        let locale = self.locale(cx);
        let work = cx
            .background_executor()
            .spawn(async move { updater::download_and_verify(&update) });
        cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(prepared) => {
                        if view.draft_is_dirty(cx) {
                            view.system.update = UpdateState::Error {
                                message: Text::UpdateDraftWarning.get(locale).to_owned(),
                            };
                            cx.notify();
                            return;
                        }
                        let mode = updater::detect_install_mode();
                        match updater::launch_installer(&prepared, mode) {
                            Ok(()) => {
                                view.system.update = UpdateState::Launching {
                                    version: format!("v{}", prepared.version),
                                };
                                cx.notify();
                                // Quit the whole process, including the resident
                                // tray, so the installer can replace arem-app.exe
                                // immediately.
                                cx.quit();
                            }
                            Err(err) => {
                                view.system.update = UpdateState::Error {
                                    message: err.message(locale),
                                };
                                cx.notify();
                            }
                        }
                    }
                    Err(err) => {
                        view.system.update = UpdateState::Error {
                            message: err.message(locale),
                        };
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn open_update_page(&mut self, url: String, cx: &mut Context<Self>) {
        if let Err(err) = arem_win::shell_execute(&url, "", None, false, false) {
            AppState::report_notice(
                &self.state,
                NoticeLevel::Error,
                Text::ReleaseNotes,
                err.to_string(),
                cx,
            );
        }
    }

    pub(super) fn updates_card(&self, cx: &mut Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let current = format!("v{}", updater::current_version());
        let busy = matches!(
            &self.system.update,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Launching { .. }
        );
        let checking = matches!(&self.system.update, UpdateState::Checking);
        let dirty = self.draft_is_dirty(cx);

        let check_button = Button::new("check-updates")
            .small()
            .secondary()
            .icon(IconName::RefreshCw)
            .label(t(if checking {
                Text::CheckingUpdates
            } else {
                Text::CheckForUpdates
            }))
            .disabled(busy)
            .on_click(cx.listener(|studio, _, _, cx| studio.check_updates(cx)));
        let version_row = setting_row(
            t(Text::CurrentVersion),
            None,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(status_badge(current, StatusTone::Muted, cx))
                .child(check_button),
            cx,
        );

        let mut status = div().w_full().flex().flex_col().gap_2();
        match &self.system.update {
            UpdateState::Idle => {
                status = status.child(note(t(Text::UpdateNotChecked), cx));
            }
            UpdateState::Checking => {
                status = status.child(div().flex().items_center().gap_2().child(status_badge(
                    t(Text::CheckingUpdates),
                    StatusTone::Warning,
                    cx,
                )));
            }
            UpdateState::UpToDate { version } => {
                status = status
                    .child(status_badge(t(Text::UpToDate), StatusTone::Success, cx))
                    .child(note(version.clone(), cx));
            }
            UpdateState::Available(update) => {
                let release_url = update.release_url.clone();
                let download = Button::new("download-update")
                    .small()
                    .primary()
                    .icon(IconName::Cloud)
                    .label(t(Text::DownloadAndInstall))
                    .disabled(dirty)
                    .on_click(cx.listener(|studio, _, _, cx| studio.install_update(cx)));
                let notes = Button::new("release-notes")
                    .small()
                    .secondary()
                    .icon(IconName::ExternalLink)
                    .label(t(Text::ReleaseNotes))
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        studio.open_update_page(release_url.clone(), cx);
                    }));
                let available = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(status_badge(
                                t(Text::UpdateAvailable),
                                StatusTone::Success,
                                cx,
                            ))
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text)
                                    .child(format!("v{}", update.version)),
                            ),
                    )
                    .when(!update.summary.is_empty(), |card| {
                        card.child(
                            div()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(update.summary.clone()),
                        )
                    })
                    .when(update.installer.is_none(), |card| {
                        card.child(note(t(Text::UpdateNoInstaller), cx))
                    })
                    .when(dirty && update.installer.is_some(), |card| {
                        card.child(Alert::warning("update-draft", t(Text::UpdateDraftWarning)))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .when(update.installer.is_some(), |row| row.child(download))
                            .child(notes),
                    );
                status = status.child(available);
            }
            UpdateState::Downloading { version } => {
                status = status
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(status_badge(
                                t(Text::DownloadingUpdate),
                                StatusTone::Warning,
                                cx,
                            ))
                            .child(note(version.clone(), cx)),
                    )
                    .child(note(t(Text::DownloadingHint), cx));
            }
            UpdateState::Launching { version } => {
                status = status
                    .child(status_badge(
                        t(Text::UpdateInstalling),
                        StatusTone::Success,
                        cx,
                    ))
                    .child(note(version.clone(), cx));
            }
            UpdateState::Error { message } => {
                status = status
                    .child(Alert::error("update-error", message.clone()))
                    .child(
                        Button::new("retry-update")
                            .small()
                            .secondary()
                            .icon(IconName::RefreshCw)
                            .label(t(Text::Retry))
                            .disabled(busy)
                            .on_click(cx.listener(|studio, _, _, cx| studio.check_updates(cx))),
                    );
            }
        }

        setting_group(
            t(Text::SoftwareUpdates),
            Some(t(Text::SoftwareUpdatesDesc).into()),
            vec![
                version_row.into_any_element(),
                setting_block(status).into_any_element(),
            ],
            cx,
        )
    }
}
