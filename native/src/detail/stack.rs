//! A branch-aware outline that navigates to each PR's own review and diff.

use std::sync::Arc;

use gpui::{
    AppContext, Context, Div, Entity, FontWeight, SharedString, Stateful, Window, div, prelude::*,
    px,
};
use review_deck_core::github::models::PullRequest;
use review_deck_core::github::stack::{PullRequestStack, StackEntry};

use crate::activity::BusyGlyph;
use crate::route::Route;
use crate::state::AppState;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::views::TEXT_XS;

#[derive(Default)]
enum Load {
    #[default]
    Idle,
    Loading,
    Ready {
        stack: Arc<PullRequestStack>,
        current: usize,
    },
    Failed(String),
}

struct CurrentPr {
    node_id: String,
    base_ref: String,
    head_ref: String,
    state: String,
}

impl CurrentPr {
    fn matches(&self, pr: &PullRequest) -> bool {
        self.node_id == pr.node_id
            && self.base_ref == pr.base_ref
            && self.head_ref == pr.head_ref
            && self.state == pr.state
    }

    fn index_in(&self, stack: &PullRequestStack) -> Option<usize> {
        stack.entries.iter().position(|entry| {
            entry.pr.node_id == self.node_id
                && entry.pr.base_ref == self.base_ref
                && entry.pr.head_ref == self.head_ref
                && entry.pr.state == self.state
        })
    }
}

pub struct ReviewStack {
    state: Entity<AppState>,
    pr: Option<CurrentPr>,
    load: Load,
    expanded: bool,
    generation: u64,
}

impl ReviewStack {
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            pr: None,
            load: Load::Idle,
            expanded: false,
            generation: 0,
        }
    }

    /// Normal detail refreshes never reload the outline. If a branch or state changes,
    /// mark an open outline stale and let the reviewer decide when to refresh it.
    pub fn set_pr(&mut self, pr: &PullRequest, cx: &mut Context<Self>) {
        if self.pr.as_ref().is_some_and(|current| current.matches(pr)) {
            return;
        }
        let first = self.pr.is_none();
        self.generation += 1;
        let current = CurrentPr {
            node_id: pr.node_id.clone(),
            base_ref: pr.base_ref.clone(),
            head_ref: pr.head_ref.clone(),
            state: pr.state.clone(),
        };
        let carried = self.state.read(cx).review_stack.as_ref().and_then(|stack| {
            current
                .index_in(stack)
                .map(|index| (Arc::clone(stack), index))
        });
        self.pr = Some(current);
        self.load = if let Some((stack, current)) = carried {
            self.expanded = true;
            Load::Ready { stack, current }
        } else if self.expanded && !first {
            self.forget_carried(cx);
            Load::Failed(
                "This pull request changed. Refresh the stack to see its current branches.".into(),
            )
        } else {
            Load::Idle
        };
        if first && self.expanded && matches!(self.load, Load::Idle) {
            self.fetch(cx);
        }
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.expanded
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.load, Load::Ready { .. })
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        if self.expanded {
            return;
        }
        self.expanded = true;
        if matches!(self.load, Load::Idle) {
            self.fetch(cx);
        }
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if !self.expanded {
            self.open(cx);
            return;
        }
        self.expanded = false;
        self.forget_carried(cx);
        cx.notify();
    }

    fn forget_carried(&self, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else { return };
        if self
            .state
            .read(cx)
            .review_stack
            .as_ref()
            .is_some_and(|carried| {
                carried
                    .entries
                    .iter()
                    .any(|entry| entry.pr.node_id == pr.node_id)
            })
        {
            self.state.update(cx, |state, _| state.review_stack = None);
        }
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        if matches!(self.load, Load::Loading) {
            return;
        }
        let Some(pr) = self.pr.as_ref() else { return };
        let Some(client) = self
            .state
            .read(cx)
            .core
            .as_ref()
            .and_then(|core| core.client())
        else {
            self.load =
                Load::Failed("Sign in to GitHub in Settings, then retry stack discovery.".into());
            cx.notify();
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        let node_id = pr.node_id.clone();
        self.forget_carried(cx);
        self.load = Load::Loading;
        let work = cx.background_spawn(async move { client.review_stack(&node_id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.load = match result {
                    Err(error) => Load::Failed(error.to_string()),
                    Ok(stack) => match this.pr.as_ref().and_then(|pr| pr.index_in(&stack)) {
                        Some(current) => Load::Ready {
                            stack: Arc::new(stack),
                            current,
                        },
                        None => Load::Failed(
                            "This pull request changed on GitHub. Refresh the pull request, then retry stack discovery.".into(),
                        ),
                    },
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn navigate(&self, node_id: &str, cx: &mut Context<Self>) {
        let Load::Ready { stack, current } = &self.load else {
            return;
        };
        if !self.expanded
            || node_id == stack.entries[*current].pr.node_id
            || !stack
                .entries
                .iter()
                .any(|entry| entry.pr.node_id == node_id)
        {
            return;
        }
        let route = Route::Detail {
            node_id: node_id.to_owned(),
        };
        self.state.update(cx, |state, cx| {
            if state.is_signed_in() {
                state.review_stack = Some(Arc::clone(stack));
                state.navigate(route, cx);
            }
        });
    }

    fn ready_panel(
        &self,
        stack: &PullRequestStack,
        current: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let entry = &stack.entries[current];
        let mut ancestors = Vec::with_capacity(entry.depth);
        let mut parent = entry.parent;
        while let Some(index) = parent {
            ancestors.push(&stack.entries[index]);
            parent = stack.entries[index].parent;
        }
        let dependents = stack.entries[current + 1..]
            .iter()
            .take_while(|next| next.depth > entry.depth);
        let mut body = div().flex().flex_col().gap_1();
        if !ancestors.is_empty() {
            body = body.child(
                section("stack-ancestors", "Inherited changes", p).children(
                    ancestors
                        .iter()
                        .rev()
                        .map(|ancestor| Self::link(ancestor, 0, p, cx)),
                ),
            );
        }

        let pr = &entry.pr;
        let base = match pr.base_repository.as_ref() {
            Some(repo) => format!("{}:{}", repo.name_with_owner, pr.base_ref),
            None => pr.base_ref.clone(),
        };
        let comparison = match entry.parent {
            Some(index) => format!(
                "Against parent #{} · {base}",
                stack.entries[index].pr.number
            ),
            None => format!("Against base · {base}"),
        };
        body = body.child(
            section("stack-current", "Current pull request", p).child(
                div()
                    .rounded_sm()
                    .bg(p.selected)
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_col()
                    .child(row_label(entry, p))
                    .child(div().w_full().text_color(p.muted).child(comparison)),
            ),
        );

        if dependents.clone().next().is_some() {
            body = body.child(
                section("stack-dependents", "Dependent changes", p).children(dependents.map(
                    |dependent| Self::link(dependent, dependent.depth - entry.depth - 1, p, cx),
                )),
            );
        }
        if pr.state != "OPEN" {
            body = body.child(notice(
                "Stack discovery is only available for open pull requests.",
                p,
            ));
        } else if stack.entries.len() == 1 && !stack.ambiguous {
            body = body.child(notice("No linked open pull requests found.", p));
        }
        if stack.ambiguous {
            body = body.child(notice(
                "Some links are hidden because more than one open pull request uses the same source branch.",
                p,
            ));
        }
        body.child(notice(
            "Each PR opens its own diff. Links stop at default branches and omit targets in sibling forks.",
            p,
        ))
    }

    fn link(entry: &StackEntry, depth: usize, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let node_id = SharedString::from(entry.pr.node_id.clone());
        let id = SharedString::from(format!("stack-pr-{node_id}"));
        div()
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .ml(px(10. * depth.min(6) as f32))
            .px_2()
            .py_1()
            .rounded_sm()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(move |style| style.bg(p.raised))
            .child(row_label(entry, p))
            .child(
                div()
                    .min_w_0()
                    .max_w(px(200.))
                    .truncate()
                    .font_family(CODE_FONT_FAMILY)
                    .text_color(p.muted)
                    .child(entry.pr.head_ref.clone()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.navigate(node_id.as_ref(), cx)))
    }
}

fn notice(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_color(p.muted).child(text.into())
}

fn section(id: &'static str, title: &'static str, p: Palette) -> Div {
    div()
        .debug_selector(move || id.into())
        .flex()
        .flex_col()
        .child(
            div()
                .px_2()
                .py_1()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.muted)
                .child(title),
        )
}

fn row_label(entry: &StackEntry, p: Palette) -> Div {
    let pr = &entry.pr;
    let number = match &pr.base_repository {
        Some(repo) => format!("{} #{}", repo.name_with_owner, pr.number),
        None => format!("#{}", pr.number),
    };
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_shrink_0()
                .text_color(p.accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(number),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(p.text)
                .child(pr.title.clone()),
        )
}

impl Render for ReviewStack {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let panel = div()
            .id("review-stack-panel")
            .debug_selector(|| "review-stack-panel".into())
            .min_w_0()
            .max_h(px(280.))
            .overflow_y_scroll()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.panel)
            .p_2()
            .text_size(px(TEXT_XS));
        match &self.load {
            Load::Idle => panel.child(notice("Waiting for pull request details…", p)),
            Load::Loading => panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(p.muted)
                    .child(div().size(px(14.)).child(BusyGlyph(p.accent)))
                    .child("Finding open pull requests on GitHub…"),
            ),
            Load::Failed(error) => panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(notice(error.clone(), p))
                    .child(refresh_button("Retry", p, cx)),
            ),
            Load::Ready { stack, current } => panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("Review stack"),
                            )
                            .child(refresh_button("Refresh stack", p, cx)),
                    )
                    .child(self.ready_panel(stack, *current, p, cx)),
            ),
        }
    }
}

fn refresh_button(label: &'static str, p: Palette, cx: &mut Context<ReviewStack>) -> Stateful<Div> {
    div()
        .id("refresh-review-stack")
        .debug_selector(|| "refresh-review-stack".into())
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(p.border)
        .text_color(p.accent)
        .cursor_pointer()
        .hover(move |style| style.bg(p.raised))
        .child(label)
        .on_click(cx.listener(|this, _, _, cx| this.fetch(cx)))
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use review_deck_core::github::fake::json_response;
    use serde_json::{Value, json};

    use super::*;
    use crate::app::Screen;
    use crate::detail::detail_tests::{
        NODE, calls, click, harness, open_detail, pr_node, set_pr_node, state,
    };
    use crate::detail::view::CentreTab;

    const ANCESTOR: &str = "PR_BASE";

    fn stack_pr(pr: &Value) -> Value {
        let repo = json!({"id": "R_APP", "nameWithOwner": "acme/app"});
        json!({
            "id": pr["id"], "number": pr["number"], "title": pr["title"], "state": pr["state"],
            "baseRefName": pr["baseRefName"], "headRefName": pr["headRefName"],
            "headRepository": repo, "baseRepository": repo
        })
    }

    fn page(nodes: Vec<Value>) -> String {
        json!({"data": {"node": {"id": "R_APP", "parent": null, "pullRequests": {
            "nodes": nodes, "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}})
        .to_string()
    }

    #[gpui::test]
    fn opening_an_inherited_pr_shows_its_own_diff_and_preserves_the_stack(cx: &mut TestAppContext) {
        let harness = harness();
        let mut original = pr_node("Stacked change", "child-oid");
        original["baseRefName"] = json!("feat-base");
        set_pr_node(&harness.fake, original.clone());
        let mut ancestor = pr_node("Inherited change", "ancestor-oid");
        ancestor["id"] = json!(ANCESTOR);
        ancestor["number"] = json!(6);
        ancestor["url"] = json!("https://github.com/acme/app/pull/6");
        ancestor["headRefName"] = json!("feat-base");
        let current = json!({"data": {"node": stack_pr(&original)}}).to_string();
        harness
            .fake
            .on_graphql("query ReviewStackCurrent", &current);
        harness.fake.queue_graphql(
            "query ReviewStackCurrent",
            r#"{"errors":[{"message":"Connection interrupted"}]}"#,
        );
        harness
            .fake
            .queue_graphql("query ReviewStackParents", &page(vec![stack_pr(&ancestor)]));
        harness
            .fake
            .queue_graphql("query ReviewStackParents", &page(vec![]));
        harness.fake.queue_graphql(
            "query ReviewStackChildren",
            &page(vec![stack_pr(&original)]),
        );
        harness
            .fake
            .queue_graphql("query ReviewStackChildren", &page(vec![]));

        let (root, view, cx) = open_detail(&harness, cx);
        assert!(calls(&harness, "query ReviewStackCurrent").is_empty());

        click(cx, "detail-review-stack");
        click(cx, "refresh-review-stack");
        assert!(cx.debug_bounds("stack-ancestors").is_some());
        assert!(cx.debug_bounds("stack-current").is_some());

        set_pr_node(&harness.fake, ancestor);
        harness.fake.on_get(
            "/pulls/6/files",
            json_response(
                r#"[{
                "filename":"src/base.rs","status":"modified","additions":1,
                "deletions":0,"changes":1,"patch":"@@ -1 +1,2 @@\n old\n+new"
            }]"#,
            ),
        );
        click(cx, "stack-pr-PR_BASE");
        let app = state(&root, cx);
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).route(),
                &Route::Detail {
                    node_id: ANCESTOR.into(),
                }
            );
            let Some(Screen::Detail(active, _)) = root.read(cx).screen() else {
                panic!("expected the ancestor's detail route");
            };
            assert_ne!(active, &view);
            let detail = active.read(cx);
            assert_eq!(detail.node_id(), ANCESTOR);
            assert_eq!(detail.centre(), CentreTab::Files);
            assert_eq!(detail.shown_paths(), vec!["src/base.rs"]);
            let stack = detail.review_stack().read(cx);
            assert!(stack.is_open() && stack.is_ready());
        });
        assert!(cx.debug_bounds("stack-dependents").is_some());
        assert!(cx.debug_bounds("stack-pr-PR_1").is_some());

        set_pr_node(&harness.fake, original);
        click(cx, "stack-pr-PR_1");
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).route(),
                &Route::Detail {
                    node_id: NODE.into(),
                }
            );
        });
        assert!(cx.debug_bounds("stack-ancestors").is_some());
        assert_eq!(calls(&harness, "query ReviewStackCurrent").len(), 2);
    }
}
