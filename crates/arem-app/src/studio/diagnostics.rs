use super::*;

impl StudioView {
    pub(super) fn menu_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let zh = locale == UiLocale::ZhCn;
        let behavior = &self.state.read(cx).draft.core.behavior;
        let processes = behavior.excluded_processes.join("\n");
        let classes = behavior.excluded_window_classes.join("\n");

        let exclusions = setting_block(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text)
                        .child(if zh {
                            "接管排除列表"
                        } else {
                            "Menu exclusions"
                        }),
                )
                .child(note(
                    if zh {
                        "每行一个名称，保存后生效。当前只接管资源管理器，排除 explorer.exe 会放行全部菜单。"
                    } else {
                        "Enter one name per line, then save. Only File Explorer is supported, so excluding explorer.exe bypasses all menus."
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(self.form_area(
                            FieldSpec::new(
                                "excluded-processes",
                                if zh { "进程文件名" } else { "Executable names" },
                                processes,
                            ),
                            window,
                            cx,
                            |studio, value, cx| {
                                studio.edit(cx, |settings| {
                                    settings.core.behavior.excluded_processes = parse_list(&value)
                                })
                            },
                        )))
                        .child(div().flex_1().min_w_0().child(self.form_area(
                            FieldSpec::new(
                                "excluded-window-classes",
                                if zh {
                                    "顶层窗口类名"
                                } else {
                                    "Top-level window classes"
                                },
                                classes,
                            )
                            .placeholder("Progman\nWorkerW"),
                            window,
                            cx,
                            |studio, value, cx| {
                                studio.edit(cx, |settings| {
                                    settings.core.behavior.excluded_window_classes =
                                        parse_list(&value)
                                })
                            },
                        ))),
                ),
        );

        let mut timing_rows = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p_3()
            .rounded(px(8.))
            .bg(palette.surface_subtle)
            .border_1()
            .border_color(palette.border);
        for row in crate::diagnostics::summary(locale) {
            timing_rows = timing_rows.child(note(row, cx));
        }

        let timings = setting_block(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.text)
                                .child(if zh {
                                    "菜单响应时间"
                                } else {
                                    "Menu response times"
                                }),
                        )
                        .child(
                            Button::new("refresh-menu-diagnostics")
                                .small()
                                .secondary()
                                .icon(IconName::RefreshCw)
                                .label(if zh {
                                    "刷新统计"
                                } else {
                                    "Refresh timings"
                                })
                                .on_click(cx.listener(|_, _, _, cx| cx.notify())),
                        ),
                )
                .child(timing_rows),
        );

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(exclusions)
            .child(div().w_full().h(px(1.)).bg(palette.divider))
            .child(timings)
    }
}

fn parse_list(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn exclusions_keep_spaces_inside_names_and_ignore_empty_lines() {
        assert_eq!(
            super::parse_list(" one two.exe \r\n\nprogman\r\n"),
            ["one two.exe", "progman"]
        );
    }
}
