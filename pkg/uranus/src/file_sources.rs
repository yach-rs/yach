//! On-demand vault and repository reads shared by the phone's Files panes.

use std::collections::{HashMap, HashSet};

use hermes::{Call, CallSuccess, PipeClient, RepositoryEntry};
use kea::{
    ListKnowledgeTreeInput, SearchKnowledgeInput, SearchMode, VaultKnowledge, VaultKnowledgeFilters,
    VaultKnowledgeTreeEntry, VaultSearchKnowledgeRequest,
};

use crate::common::{HostReason, HostStatus};

/// A loaded folder keeps the host's truncation fact alongside its immediate children.
pub(crate) struct RepositoryFolder {
    pub(crate) entries: Vec<RepositoryEntry>,
    pub(crate) truncated: bool,
    pub(crate) status: HostStatus,
}

/// The vault tree and search results are mutually exclusive presentations.
pub(crate) enum VaultView<'a> {
    Tree(&'a [VaultKnowledgeTreeEntry]),
    Hits(&'a [VaultKnowledge]),
}

/// Retained answers for one project vault or the personal vault.
pub(crate) struct FileSources {
    pub(crate) project_id: Option<String>,
    pub(crate) vault: Vec<VaultKnowledgeTreeEntry>,
    pub(crate) vault_status: HostStatus,
    pub(crate) query: String,
    pub(crate) hits: Vec<VaultKnowledge>,
    pub(crate) search_status: HostStatus,
    pub(crate) folders: HashMap<String, RepositoryFolder>,
}

impl FileSources {
    pub(crate) fn new(project_id: Option<String>) -> Self {
        Self {
            project_id,
            vault: Vec::new(),
            vault_status: HostStatus::Idle,
            query: String::new(),
            hits: Vec::new(),
            search_status: HostStatus::Idle,
            folders: HashMap::new(),
        }
    }

    /// Select the tree for an empty query and the results for a content search.
    pub(crate) fn vault_view(&self) -> VaultView<'_> {
        if self.query.trim().is_empty() {
            VaultView::Tree(&self.vault)
        } else {
            VaultView::Hits(&self.hits)
        }
    }

    fn set_query(&mut self, query: String) {
        self.query = query;
        self.hits.clear();
        self.search_status = if self.query.trim().is_empty() {
            HostStatus::Idle
        } else {
            HostStatus::Loading
        };
    }

    /// Called on pane open or retry, never on a timer.
    pub(crate) async fn load(&mut self, client: &PipeClient) {
        self.folders.clear();
        self.vault_status = HostStatus::Loading;
        let result = match client.host() {
            Some(host) => {
                host.call::<_, kea::KnowledgeTreeListedOutput>(
                    kea::knowledge_operation_descriptors_with_root_error::<hades::utils::error::YachError>(),
                    "listKnowledgeTree",
                    ListKnowledgeTreeInput {
                        vault: self.project_id.clone(),
                    },
                )
                .await
            }
            None => Err(hermes::BusError::TransportUnavailable),
        };
        self.vault_status = match result {
            Ok(output) => {
                self.vault = output.entries;
                HostStatus::Populated
            }
            Err(error) => crate::shell::bus_status(Err(error)),
        };
        if self.project_id.is_some() {
            self.folder(client, "").await;
        }
        if !self.query.trim().is_empty() {
            self.search(client, self.query.clone()).await;
        }
    }

    /// Reads exactly one directory when its caret opens or the user retries it.
    pub(crate) async fn folder(&mut self, client: &PipeClient, path: &str) {
        let Some(project_id) = self.project_id.clone() else {
            return;
        };
        self.folders.insert(
            path.to_owned(),
            RepositoryFolder {
                entries: Vec::new(),
                truncated: false,
                status: HostStatus::Loading,
            },
        );
        let folder = match client
            .request(Call::ListRepositoryFolder {
                project_id,
                folder: path.to_owned(),
            })
            .await
        {
            Ok(CallSuccess::RepositoryFolder { entries, truncated }) => RepositoryFolder {
                entries,
                truncated,
                status: HostStatus::Populated,
            },
            Ok(CallSuccess::RepositoryFileTooLarge { .. }) => RepositoryFolder {
                entries: Vec::new(),
                truncated: true,
                status: HostStatus::Unavailable(HostReason::TooLarge),
            },
            Ok(CallSuccess::RepositoryUnavailable { .. }) => RepositoryFolder {
                entries: Vec::new(),
                truncated: false,
                status: HostStatus::Unavailable(HostReason::NotAvailable),
            },
            Ok(_) => RepositoryFolder {
                entries: Vec::new(),
                truncated: false,
                status: HostStatus::ErrorWithRetry(HostReason::HostError),
            },
            Err(error) => RepositoryFolder {
                entries: Vec::new(),
                truncated: false,
                status: crate::shell::call_status(Err(error)),
            },
        };
        self.folders.insert(path.to_owned(), folder);
    }

    /// An empty query restores the retained tree; only vault content is searched.
    pub(crate) async fn search(&mut self, client: &PipeClient, query: String) {
        self.set_query(query);
        if self.query.trim().is_empty() {
            return;
        }
        let Some(host) = client.host() else {
            self.search_status = HostStatus::ErrorWithRetry(HostReason::TransportUnavailable);
            return;
        };
        let input = |mode| SearchKnowledgeInput {
            vault: self.project_id.clone(),
            mode,
            request: VaultSearchKnowledgeRequest {
                query: self.query.clone(),
                filters: VaultKnowledgeFilters::default(),
                limit: 100,
            },
        };
        let (similar, full) = tokio::join!(
            host.call::<_, kea::KnowledgeSearchedOutput>(
                kea::knowledge_operation_descriptors_with_root_error::<hades::utils::error::YachError>(),
                "searchKnowledge",
                input(SearchMode::Similarity)
            ),
            host.call::<_, kea::KnowledgeSearchedOutput>(
                kea::knowledge_operation_descriptors_with_root_error::<hades::utils::error::YachError>(),
                "searchKnowledge",
                input(SearchMode::FullText)
            ),
        );
        match (similar, full) {
            (Ok(similar), Ok(full)) => {
                let mut seen = HashSet::new();
                self.hits = similar
                    .0
                    .results
                    .into_iter()
                    .chain(full.0.results)
                    .map(|hit| hit.knowledge)
                    .filter(|doc| seen.insert(doc.path.clone()))
                    .collect();
                self.search_status = HostStatus::Populated;
            }
            (Err(error), _) | (_, Err(error)) => self.search_status = crate::shell::bus_status(Err(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileSources, VaultView};

    #[test]
    fn search_replaces_tree_and_clearing_restores_it() {
        let mut sources = FileSources::new(None);
        assert!(matches!(sources.vault_view(), VaultView::Tree(_)));
        sources.set_query("needle".into());
        assert!(matches!(sources.vault_view(), VaultView::Hits(_)));
        sources.set_query(String::new());
        assert!(matches!(sources.vault_view(), VaultView::Tree(_)));
    }
}
