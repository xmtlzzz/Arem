use super::*;

impl StudioView {
    pub(super) fn menu_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let zh = locale == UiLocale::ZhCn;
        let behavior = &self.state.read(cx).draft.core.behavior;
        let processes = behavior.excluded_processes.join("\n");
        let classes = behavior.excluded_window_classes.join("\n");
        let rules = card(if zh { "接管排除列表" } else { "Menu exclusions" }, cx)
            .child(note(if zh {
                "每行一个名称，保存后生效。当前只接管资源管理器，排除 explorer.exe 会放行全部菜单。"
            } else {
                "Enter one name per line, then save. Only File Explorer is supported, so excluding explorer.exe bypasses all menus."
            }, cx))
            .child(self.form_area(
                FieldSpec::new("excluded-processes", if zh { "进程文件名" } else { "Executable names" }, processes),
                window, cx, |studio, value, cx| studio.edit(cx, |settings| {
                    settings.core.behavior.excluded_processes = parse_list(&value)
                }),
            ))
            .child(self.form_area(
                FieldSpec::new("excluded-window-classes", if zh { "顶层窗口类名" } else { "Top-level window classes" }, classes)
                    .placeholder("Progman\nWorkerW"),
                window, cx, |studio, value, cx| studio.edit(cx, |settings| {
                    settings.core.behavior.excluded_window_classes = parse_list(&value)
                }),
            ));
        let mut stats = card(
            if zh {
                "菜单响应时间"
            } else {
                "Menu response times"
            },
            cx,
        );
        for row in crate::diagnostics::summary(locale) {
            stats = stats.child(note(row, cx));
        }
        stats = stats.child(note(if zh {
            "连续 3 次显示失败后，文件右键会自动使用系统菜单 30 秒。计时截至窗口可见，包含项不重复相加。"
        } else {
            "After three display failures Explorer uses its native menu for 30 seconds. Timings end at window visibility. Subtotals overlap."
        }, cx));
        if crate::diagnostics::cooling_down() {
            stats = stats.child(
                div().child(
                    Button::new("retry-menu")
                        .small()
                        .secondary()
                        .label(if zh {
                            "立即重试接管"
                        } else {
                            "Retry now"
                        })
                        .on_click(cx.listener(|_, _, _, cx| {
                            crate::diagnostics::retry_now();
                            cx.notify();
                        })),
                ),
            );
        }
        stats = stats.child(
            div().child(
                Button::new("refresh-menu-diagnostics")
                    .small()
                    .secondary()
                    .label(if zh {
                        "刷新统计"
                    } else {
                        "Refresh timings"
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.notify())),
            ),
        );
        div().flex().flex_col().gap_4().child(rules).child(stats)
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
