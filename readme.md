# Review Deck

<img src="native/bundle/AppIcon.svg" width="96" height="96" alt="Review Deck icon">

Review Deck is a native macOS app for tracking and reviewing GitHub pull requests. Resume a review at the last file you opened, or review a stack of dependent PRs in order.

## Screenshots

**My Pull Requests**

![Review Deck showing open pull requests across four repositories](screenshots/home.png)

**Pull request detail**

![An open pull request with the file tree, inline diff, reviewers, and checks](screenshots/pull-request.png)

## Run locally

Install the Rust version pinned in [`.tool-versions`](.tool-versions), then run:

```sh
make run
```

On first launch, enter a GitHub personal access token with `repo`, `read:org`, and `read:user` scopes.

Press `Cmd+K` for the command palette or `?` for keyboard shortcuts.

## Development

- `make test` runs the workspace tests.
- `make visual-smoke` captures native UI fixtures in `target/visual-smoke/` without using live GitHub data.
- `make lint` runs Clippy and checks formatting.
- `make bundle` builds the macOS app bundle.
- `make install` builds and installs the app in `/Applications`.
