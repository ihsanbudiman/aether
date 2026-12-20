use super::State;
use crate::{
    dialogs::{action, frame, hint, primary, secondary},
    ui::*,
};

impl State {
    pub fn changes_panel(&self) -> El {
        if self.team_blocked() {
            return frame(
                "Change history",
                480.,
                hint("This workspace is locked. Check your access with the administrator."),
                None,
            );
        }
        let browser = &self.versions;
        let source = if self.is_linked() {
            segmented(
                [(false, "On this device"), (true, "Team history")].map(|(team, name)| {
                    action(segment(name, team == browser.team), name, move |s, _| {
                        if s.versions.team != team {
                            s.open_changes(team);
                        }
                    })
                }),
            )
        } else {
            bold("On this device", 13., INK)
        };
        let workspace = self
            .team_label(self.workspace_id())
            .unwrap_or_else(|| self.workspace_name().to_owned());
        let nav = line(8.)
            .child(source)
            .child(
                label(&workspace, 13., MUT)
                    .help(&workspace)
                    .min_w(0.)
                    .grow(1.)
                    .truncate_middle(),
            )
            .child(secondary("Refresh", State::load_changes))
            .children(
                (!browser.before.is_empty()).then(|| secondary("Newer", State::newer_changes)),
            )
            .children(
                browser
                    .changes
                    .last()
                    .is_some_and(|entry| entry.number > 1)
                    .then(|| secondary("Older", State::older_changes)),
            );
        let mut list = col()
            .key(format!("changes-{}", browser.attempt))
            .w(286.)
            .gap(2.)
            .scroll(Default::default());
        for (i, entry) in browser.changes.iter().enumerate() {
            let control = col()
                .h(45.)
                .px(7.)
                .py(4.)
                .radius(5.)
                .hover_fill(rgb(HOVER))
                .child(bold(&entry.title, 13., INK).truncate_middle())
                .child(label(&entry.detail, 12., MUT).truncate());
            let control = if i == browser.selected {
                control.fill(rgb(ROW_SELECTED))
            } else {
                control
            };
            list = list.child(
                action(control, &entry.title, move |s, _| s.select_change(i))
                    .key(format!("change-{}", entry.number)),
            );
        }
        let mut detail = col()
            .key(format!(
                "change-detail-{}-{}",
                browser.attempt, browser.selected
            ))
            .gap(6.)
            .min_w(0.)
            .grow(1.)
            .padding(9.)
            .radius(6.)
            .fill(rgb(WELL))
            .scroll(Default::default());
        if let Some(entry) = browser.changes.get(browser.selected) {
            detail = detail
                .child(bold(&entry.title, 13., INK).wrap_anywhere())
                .child(hint(&entry.detail))
                .child(hint(&format!("Item: {}", entry.item_id)));
        }
        if let Some((number, request)) = &browser.pinned {
            detail = detail.child(
                label(&format!("Pinned: {number} · {}", request.name), 12., GOLD).wrap_anywhere(),
            );
        }
        detail = detail.child(mono(&browser.diff, 12., SOFT).wrap_anywhere());
        let content = col().gap(9.).children([
            nav,
            row().h(286.).gap(10.).children([list, detail]),
            hint("Restore opens a draft tab. Save to apply changes to the workspace."),
        ]);
        let mut actions = line(8.)
            .child(secondary("Close", State::dismiss))
            .child(spacer());
        if browser.pinned.is_some() {
            actions = actions.child(secondary("Clear pin", State::pin_change));
        } else if browser.draft.is_some() {
            actions = actions.child(secondary("Pin for comparison", State::pin_change));
        }
        if browser.draft.is_some() {
            actions = actions
                .child(secondary("Restore as copy", |s| s.restore_change(true)))
                .child(primary("Restore as draft", |s, _| s.restore_change(false)));
        }
        frame("Change history", 720., content, Some(actions))
    }
}
