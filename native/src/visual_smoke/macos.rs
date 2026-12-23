#[path = "capture.rs"]
mod capture;
#[path = "fixtures.rs"]
mod fixtures;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::{
    App, AppContext as _, Application, AsyncApp, Bounds, Entity, Focusable as _, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use review_deck_core::services::Core;
use review_deck_native::app::{Root, Screen};
use review_deck_native::detail::PrDetail;
use review_deck_native::detail::diff_pane::ToggleFocusMode;
use review_deck_native::detail::view::{Approve, CentreTab};
use review_deck_native::palette::{PaletteItem, TogglePalette};
use review_deck_native::prs::ListKey;
use review_deck_native::route::Route;
use review_deck_native::state::AppState;
use review_deck_native::{assets, initialize_ui};

const READY_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) fn run(output: PathBuf) -> Result<()> {
    std::fs::create_dir_all(&output).with_context(|| format!("creating {}", output.display()))?;
    // On macOS 0.2.2, headless runs the main CFRunLoop and supports hidden native windows,
    // without the application delegate changing the activation policy to Regular.
    Application::headless()
        .with_assets(assets::Assets)
        .run(move |cx| {
            initialize_ui(cx);
            cx.spawn(async move |cx| {
                let result = capture_fixtures(&output, cx).await;
                // The fixture databases have already been removed. Do not stop the CFRunLoop:
                // GPUI 0.2.2 would fall through into its ordinary (activating) AppKit loop.
                if let Err(error) = result {
                    eprintln!("visual smoke: {error:#}");
                    std::process::exit(1);
                }
                std::process::exit(0);
            })
            .detach();
        });
    anyhow::bail!("GPUI stopped before visual smoke completed")
}

async fn capture_fixtures(output: &Path, cx: &mut AsyncApp) -> Result<()> {
    let dbs = tempfile::tempdir().context("creating fixture database directory")?;
    large_diff(dbs.path(), output, cx)
        .await
        .context("large diff fixture")?;
    palette(dbs.path(), output, cx)
        .await
        .context("palette search fixture")?;
    failed_sign_in(dbs.path(), output, cx)
        .await
        .context("failed sign-in fixture")?;
    review_progress(dbs.path(), output, cx)
        .await
        .context("resume and stack review fixture")?;
    showcase(dbs.path(), output, cx)
        .await
        .context("README showcase fixture")?;
    Ok(())
}

async fn large_diff(dbs: &Path, output: &Path, cx: &mut AsyncApp) -> Result<()> {
    let (core, fixtures::ReviewGate { started, resume }) =
        fixtures::large_diff(&dbs.join("diff.db"))?;
    let fixture = FixtureWindow::open(
        core,
        Some(Route::Detail {
            node_id: fixtures::LARGE_ID.into(),
        }),
        cx,
    )?;
    let detail = fixture.detail(cx)?;
    wait_for(
        cx,
        &detail,
        "PR, checks, commits, comments and files",
        |detail, _| {
            detail.pull_request().is_some()
                && !detail.is_refreshing()
                && detail.check_runs().is_some()
                && detail.pr_commits().is_some()
                && detail.comments().is_some()
                && detail.shown_paths().len() == fixtures::FILE_COUNT
        },
    )
    .await?;

    let pane = fixture.update(cx, |_, cx| detail.read(cx).diff_pane().clone())?;
    // Installing the prepared syntax/diff data happens after the detail loads the file list.
    wait_for(cx, &pane, "prepared file diff", |pane, _| {
        pane.selected_path() == Some(fixtures::FIRST_FILE)
    })
    .await?;
    fixture.update(cx, |window, cx| {
        detail.update(cx, |detail, cx| {
            detail.select_tab(CentreTab::Files, window, cx)
        });
        pane.update(cx, |pane, cx| pane.open_file(fixtures::FIRST_FILE, cx));
        pane.read(cx).focus_handle(cx).focus(window);
    })?;
    wait_for(cx, &pane, "selected file diff to expand", |pane, _| {
        pane.is_expanded(fixtures::FIRST_FILE)
    })
    .await?;
    fixture.save(output, "large-diff.png", cx)?;

    fixture.update(cx, |window, cx| {
        window.dispatch_action(Box::new(ToggleFocusMode), cx)
    })?;
    wait_for(cx, &pane, "diff focus mode", |pane, _| pane.focus_mode()).await?;
    fixture.save(output, "diff-focus.png", cx)?;
    fixture.update(cx, |window, cx| {
        window.dispatch_action(Box::new(ToggleFocusMode), cx)
    })?;
    wait_for(cx, &pane, "normal diff layout restored", |pane, _| {
        !pane.focus_mode()
    })
    .await?;

    fixture.update(cx, |window, cx| {
        window.dispatch_action(Box::new(Approve), cx)
    })?;
    within(
        cx,
        "the approval request to reach GitHub's fake transport",
        started,
    )
    .await??;
    wait_for(cx, &detail, "Approve button to be busy", |detail, _| {
        detail.action_state().approving
    })
    .await?;
    fixture.save(output, "busy-approve.png", cx)?;
    drop(resume);
    fixture.close(cx)
}

async fn palette(dbs: &Path, output: &Path, cx: &mut AsyncApp) -> Result<()> {
    let core = fixtures::palette(&dbs.join("palette.db"))?;
    let fixture = FixtureWindow::open(core, None, cx)?;
    wait_for(cx, &fixture.state, "My PRs fixture list", |state, _| {
        !state.prs.list(ListKey::MyPrs).loading && state.prs.items(ListKey::MyPrs).len() == 3
    })
    .await?;
    fixture.update(cx, |window, cx| {
        window.dispatch_action(Box::new(TogglePalette), cx)
    })?;
    wait_for(cx, &fixture.root, "command palette to open", |root, _| {
        root.palette().is_some()
    })
    .await?;
    fixture.update(cx, |window, cx| {
        let palette = fixture
            .root
            .read(cx)
            .palette()
            .context("palette closed unexpectedly")?
            .clone();
        palette.update(cx, |palette, cx| {
            palette.set_query(fixtures::QUERY, window, cx)
        });
        let palette = palette.read(cx);
        let mut matching: Vec<_> = palette
            .items()
            .into_iter()
            .filter_map(|item| match item {
                PaletteItem::Pr(pr) => Some(pr.node_id),
                _ => None,
            })
            .collect();
        matching.sort_unstable();
        ensure!(
            palette.query(cx) == fixtures::QUERY && matching == fixtures::PALETTE_IDS,
            "unexpected palette results for {:?}: {matching:?}",
            fixtures::QUERY
        );
        Ok::<_, anyhow::Error>(())
    })??;
    fixture.save(output, "palette-search.png", cx)?;
    fixture.close(cx)
}

async fn failed_sign_in(dbs: &Path, output: &Path, cx: &mut AsyncApp) -> Result<()> {
    let core = fixtures::rejected_login(&dbs.join("sign-in.db"))?;
    let fixture = FixtureWindow::open(core.clone(), None, cx)?;
    fixture.update(cx, |window, cx| {
        let Some(Screen::Onboarding(onboarding)) = fixture.root.read(cx).screen() else {
            anyhow::bail!("onboarding did not open");
        };
        let form = onboarding.read(cx).form().clone();
        let input = form.read(cx).input().clone();
        input.update(cx, |input, cx| {
            input.set_value("fixture-invalid-token", window, cx)
        });
        form.update(cx, |form, cx| form.submit(cx));
        Ok::<_, anyhow::Error>(())
    })??;
    wait_for(
        cx,
        &fixture.state,
        "rejected sign-in to settle",
        |state, _| {
            !state.login_pending
                && state.auth_error.is_some()
                && state.route() == &Route::Onboarding
        },
    )
    .await?;
    ensure!(
        core.settings().get_setting("github_token")?.is_none(),
        "rejected token was persisted"
    );
    fixture.save(output, "failed-sign-in.png", cx)?;
    fixture.close(cx)
}

async fn review_progress(dbs: &Path, output: &Path, cx: &mut AsyncApp) -> Result<()> {
    let (core, fake) = fixtures::review_progress(&dbs.join("review-progress.db"))?;
    let route = Route::Detail {
        node_id: fixtures::REVIEW_ID.into(),
    };
    let fixture = FixtureWindow::open(core.clone(), Some(route.clone()), cx)?;
    let detail = fixture.detail(cx)?;
    wait_for(
        cx,
        &detail,
        "the first visit's reviewed revision",
        |detail, _| {
            !detail.is_refreshing()
                && detail
                    .pull_request()
                    .is_some_and(|pr| pr.head_ref_oid == fixtures::REVIEW_BEFORE)
        },
    )
    .await?;
    let pane = fixture.update(cx, |_, cx| detail.read(cx).diff_pane().clone())?;
    wait_for(cx, &pane, "prepared checkpoint files", |pane, _| {
        pane.selected_path() == Some(fixtures::FIRST_FILE)
    })
    .await?;
    fixture.update(cx, |window, cx| {
        detail.update(cx, |detail, cx| {
            detail.select_tab(CentreTab::Files, window, cx)
        });
        pane.update(cx, |pane, cx| pane.open_file(fixtures::REVIEW_FILE, cx));
    })?;
    fixture.close(cx)?;
    drop(detail);

    fixtures::push_review_commit(&fake);
    let fixture = FixtureWindow::open(core, Some(route), cx)?;
    let detail = fixture.detail(cx)?;
    wait_for(
        cx,
        &detail,
        "the next visit's newer revision",
        |detail, _| {
            !detail.is_refreshing()
                && detail
                    .pull_request()
                    .is_some_and(|pr| pr.head_ref_oid == fixtures::REVIEW_AFTER)
        },
    )
    .await?;

    let stack = fixture.update(cx, |_, cx| detail.read(cx).review_stack().clone())?;
    fixture.update(cx, |_, cx| stack.update(cx, |stack, cx| stack.open(cx)))?;
    wait_for(cx, &stack, "discovered review stack", |stack, _| {
        stack.is_ready()
    })
    .await?;
    fixture.save(output, "review-stack.png", cx)?;

    fixture.update(cx, |window, cx| {
        stack.update(cx, |stack, cx| stack.toggle(cx));
        detail.update(cx, |detail, cx| detail.resume_review(window, cx));
    })?;
    wait_for(cx, &detail, "resume comparison pane", |detail, _| {
        detail.resume_diff_pane().is_some()
    })
    .await?;
    let comparison = fixture.update(cx, |_, cx| {
        detail
            .read(cx)
            .resume_diff_pane()
            .cloned()
            .context("resume comparison closed")
    })??;
    wait_for(
        cx,
        &comparison,
        "the resumed file in the comparison",
        |pane, _| {
            pane.selected_path() == Some(fixtures::REVIEW_FILE)
                && pane.is_expanded(fixtures::REVIEW_FILE)
        },
    )
    .await?;
    fixture.save(output, "resume-review.png", cx)?;
    fixture.close(cx)
}

async fn showcase(dbs: &Path, output: &Path, cx: &mut AsyncApp) -> Result<()> {
    let core = fixtures::showcase(&dbs.join("showcase.db"))?;
    let fixture = FixtureWindow::open(core, None, cx)?;
    wait_for(
        cx,
        &fixture.state,
        "multi-repository PR queue",
        |state, _| {
            !state.prs.list(ListKey::MyPrs).loading
                && state.prs.items(ListKey::MyPrs).len() == fixtures::SHOWCASE_PRS
        },
    )
    .await?;
    fixture.save(output, "home.png", cx)?;

    fixture.update(cx, |_, cx| {
        fixture.state.update(cx, |state, cx| {
            state.navigate(
                Route::Detail {
                    node_id: fixtures::LARGE_ID.into(),
                },
                cx,
            )
        })
    })?;
    let detail = fixture.detail(cx)?;
    wait_for(cx, &detail, "showcase PR and its checks", |detail, _| {
        !detail.is_refreshing()
            && detail.pull_request().is_some()
            && detail.shown_paths().len() == fixtures::FILE_COUNT
            && detail.check_runs().is_some_and(|checks| checks.len() == 3)
            && detail
                .pr_commits()
                .is_some_and(|commits| commits.len() == 1)
    })
    .await?;
    let pane = fixture.update(cx, |_, cx| detail.read(cx).diff_pane().clone())?;
    wait_for(cx, &pane, "showcase diff", |pane, _| {
        pane.selected_path() == Some(fixtures::FIRST_FILE)
    })
    .await?;
    fixture.update(cx, |window, cx| {
        detail.update(cx, |detail, cx| {
            detail.select_tab(CentreTab::Files, window, cx)
        });
        pane.update(cx, |pane, cx| pane.open_file(fixtures::FIRST_FILE, cx));
    })?;
    fixture.save(output, "pull-request.png", cx)?;
    fixture.close(cx)
}

struct FixtureWindow {
    window: WindowHandle<gpui_component::Root>,
    root: Entity<Root>,
    state: Entity<AppState>,
}

impl FixtureWindow {
    fn open(core: Arc<Core>, route: Option<Route>, cx: &mut AsyncApp) -> Result<Self> {
        let fixture = cx.update(|cx| {
            let state = cx.new(|cx| {
                let mut state = AppState::with_core(core);
                // No workspace tooling, poller, notification or external image client runs.
                state.workspace = None;
                if let Some(route) = route {
                    state.navigate(route, cx);
                }
                state
            });
            let mut root = None;
            let window = cx.open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(-10_000.), px(-10_000.)),
                        size: size(px(1440.), px(900.)),
                    })),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Review Deck Visual Smoke".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(16.), px(15.))),
                    }),
                    ..WindowOptions::default()
                },
                |window, cx| {
                    let view = cx.new(|cx| Root::new(state.clone(), window, cx));
                    root = Some(view.clone());
                    cx.new(|cx| gpui_component::Root::new(view, window, cx))
                },
            )?;
            Ok::<_, anyhow::Error>(Self {
                window,
                state,
                root: root.context("GPUI did not construct the fixture root")?,
            })
        })??;
        let native = fixture.update(cx, |window, _| capture::View::from_window(window))??;
        native.initialize_backing();
        Ok(fixture)
    }

    fn detail(&self, cx: &mut AsyncApp) -> Result<Entity<PrDetail>> {
        self.update(cx, |_, cx| match self.root.read(cx).screen() {
            Some(Screen::Detail(detail, _)) => Ok(detail.clone()),
            _ => anyhow::bail!("detail did not open"),
        })?
    }

    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut Window, &mut App) -> T,
    ) -> Result<T> {
        self.window.update(cx, |_, window, cx| f(window, cx))
    }

    fn save(&self, output: &Path, name: &str, cx: &mut AsyncApp) -> Result<()> {
        let path = output.join(name);
        self.update(cx, |window, _| capture::View::from_window(window))??
            .save(&path)
            .with_context(|| format!("capturing {}", path.display()))?;
        println!("{}", path.display());
        Ok(())
    }

    fn close(self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |window, _| window.remove_window())
    }
}

async fn wait_for<T: 'static>(
    cx: &AsyncApp,
    entity: &Entity<T>,
    label: &str,
    ready: impl Fn(&T, &App) -> bool + 'static,
) -> Result<()> {
    let (send, done) = oneshot::channel();
    let _observer = cx.update(|cx| {
        if ready(entity.read(cx), cx) {
            send.send(()).ok();
            None
        } else {
            let mut send = Some(send);
            Some(cx.observe(entity, move |entity, cx| {
                if ready(entity.read(cx), cx)
                    && let Some(send) = send.take()
                {
                    send.send(()).ok();
                }
            }))
        }
    })?;
    within(cx, label, done)
        .await?
        .context("fixture observer dropped before completion")
}

async fn within<F: Future>(cx: &AsyncApp, label: &str, future: F) -> Result<F::Output> {
    let watchdog = cx.background_executor().timer(READY_TIMEOUT);
    match select(std::pin::pin!(future), std::pin::pin!(watchdog)).await {
        Either::Left((result, _)) => Ok(result),
        Either::Right(_) => anyhow::bail!("timed out waiting for {label}"),
    }
}
