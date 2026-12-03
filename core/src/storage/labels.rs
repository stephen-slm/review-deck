use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::github::models::Label;

impl Db {
    /// Replace all cached labels for a repository.
    pub fn upsert_repo_labels(&self, owner: &str, repo: &str, labels: &[Label]) -> Result<()> {
        self.with_conn(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM repo_labels WHERE repo_owner = ? AND repo_name = ?",
                [owner, repo],
            )?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO repo_labels (repo_owner, repo_name, label_id, label_name, label_color)
                     VALUES (?, ?, ?, ?, ?)",
                )?;
                for l in labels {
                    stmt.execute([owner, repo, &l.id, &l.name, &l.color])?;
                }
            }
            tx.commit()
        })
        .with_context(|| format!("upsert labels for {owner}/{repo}"))
    }

    /// Cached labels for a repository, ordered by name.
    pub fn get_repo_labels(&self, owner: &str, repo: &str) -> Result<Vec<Label>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT label_id, label_name, label_color FROM repo_labels WHERE repo_owner = ? AND repo_name = ? ORDER BY label_name ASC",
            )?;
            let rows = stmt.query_map([owner, repo], |r| {
                Ok(Label { id: r.get(0)?, name: r.get(1)?, color: r.get(2)? })
            })?;
            rows.collect()
        })
        .context("get repo labels")
    }
}

#[cfg(test)]
mod tests {
    use crate::github::models::Label;
    use crate::storage::test_db;

    fn label(id: &str, name: &str) -> Label {
        Label {
            id: id.into(),
            name: name.into(),
            color: "ff0000".into(),
        }
    }

    #[test]
    fn labels_upsert_get() {
        let db = test_db();
        db.upsert_repo_labels("acme", "app", &[label("1", "bug"), label("2", "area")])
            .unwrap();
        db.upsert_repo_labels("acme", "other", &[label("3", "docs")])
            .unwrap();
        let names: Vec<_> = db
            .get_repo_labels("acme", "app")
            .unwrap()
            .into_iter()
            .map(|l| l.name)
            .collect();
        assert_eq!(names, ["area", "bug"]);

        db.upsert_repo_labels("acme", "app", &[label("4", "feature")])
            .unwrap();
        assert_eq!(
            db.get_repo_labels("acme", "app").unwrap(),
            [label("4", "feature")]
        );
        assert_eq!(db.get_repo_labels("acme", "other").unwrap().len(), 1);
    }
}
