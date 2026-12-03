//! Screens and browser-style back history, mirroring the React router.

/// Keeps a long session from growing history without bound.
const MAX_HISTORY: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Onboarding,
    MyPrs,
    Reviews,
    Flagged,
    Settings,
    Detail { node_id: String },
}

impl Route {
    /// Cmd+1..4 targets, as `TAB_ROUTES` in `frontend/src/hooks/useVimNavigation.ts`.
    /// That list has four entries, so Cmd+5 has no destination.
    pub const TABS: [Route; 4] = [
        Route::MyPrs,
        Route::Reviews,
        Route::Flagged,
        Route::Settings,
    ];

    pub fn tab(index: usize) -> Option<Route> {
        Self::TABS.get(index).cloned()
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::Onboarding => "Welcome",
            Self::MyPrs => "My PRs",
            Self::Reviews => "Reviews",
            Self::Flagged => "Flagged",
            Self::Settings => "Settings",
            Self::Detail { .. } => "Pull Request",
        }
    }

    /// The React route this screen replaces, for parity notes and logs.
    pub fn web_path(&self) -> String {
        match self {
            Self::Onboarding => "/onboarding".into(),
            Self::MyPrs => "/my-prs".into(),
            Self::Reviews => "/review-requests".into(),
            Self::Flagged => "/flagged".into(),
            Self::Settings => "/global-settings".into(),
            Self::Detail { node_id } => format!("/pr/{node_id}"),
        }
    }
}

/// Current route plus the routes Backspace returns to.
#[derive(Debug)]
pub struct Navigator {
    current: Route,
    back: Vec<Route>,
}

impl Navigator {
    pub fn new(initial: Route) -> Self {
        Self {
            current: initial,
            back: Vec::new(),
        }
    }

    pub fn current(&self) -> &Route {
        &self.current
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Opens `route`, remembering the current one. Re-opening the current route is a no-op.
    pub fn push(&mut self, route: Route) -> bool {
        if route == self.current {
            return false;
        }
        let previous = std::mem::replace(&mut self.current, route);
        self.back.push(previous);
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
        true
    }

    /// Swaps the current route without adding history, like `<Navigate replace>`.
    pub fn replace(&mut self, route: Route) -> bool {
        if route == self.current {
            return false;
        }
        self.current = route;
        true
    }

    /// Returns to the previous route; false when there is none.
    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(route) => {
                self.current = route;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_and_back_walk_history_in_reverse() {
        let mut nav = Navigator::new(Route::MyPrs);
        assert!(!nav.back());
        assert!(nav.push(Route::Reviews));
        assert!(!nav.push(Route::Reviews), "same route adds no history");
        assert!(nav.push(Route::Detail {
            node_id: "PR_1".into()
        }));
        assert!(nav.back());
        assert_eq!(nav.current(), &Route::Reviews);
        assert!(nav.back());
        assert_eq!(nav.current(), &Route::MyPrs);
        assert!(!nav.can_go_back());
    }

    #[test]
    fn replace_keeps_history_and_tabs_follow_web_order() {
        let mut nav = Navigator::new(Route::Onboarding);
        nav.replace(Route::MyPrs);
        assert!(!nav.can_go_back());
        assert_eq!(Route::tab(1), Some(Route::Reviews));
        assert_eq!(Route::tab(3).unwrap().web_path(), "/global-settings");
        assert_eq!(Route::tab(4), None);
    }

    #[test]
    fn history_is_bounded() {
        let mut nav = Navigator::new(Route::MyPrs);
        for i in 0..(MAX_HISTORY + 10) {
            nav.push(Route::Detail {
                node_id: i.to_string(),
            });
        }
        assert_eq!(nav.back.len(), MAX_HISTORY);
    }
}
