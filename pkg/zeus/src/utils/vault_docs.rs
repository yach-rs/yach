use std::collections::HashSet;

use aves::bus::BusRpcContext;
use kea::{
    GetKnowledgeInput, KnowledgeError, ListKnowledgeTreeInput, SearchKnowledgeInput, SearchMode, VaultKnowledge,
    VaultKnowledgeFilters, VaultKnowledgeTreeEntry, VaultSearchKnowledgeRequest, dispatch_get_knowledge,
    dispatch_list_knowledge_tree, dispatch_search_knowledge,
};
use serde_json::{Map, Value};

/// Read the tree of either the personal vault or a project vault.
pub(crate) async fn vault_tree(
    requests: &BusRpcContext,
    vault: Option<String>,
) -> Result<Vec<VaultKnowledgeTreeEntry>, KnowledgeError> {
    dispatch_list_knowledge_tree(requests, ListKnowledgeTreeInput { vault })
        .await
        .map(|output| output.entries)
}

/// Read a vault record, retaining its parsed front matter and body.
pub(crate) async fn vault_document(
    requests: &BusRpcContext,
    vault: Option<String>,
    path: String,
) -> Result<VaultKnowledge, KnowledgeError> {
    dispatch_get_knowledge(requests, GetKnowledgeInput { vault, request: path })
        .await
        .map(|output| output.knowledge)
}

/// Search both indexes, preserving similarity order and appending full-text-only records.
pub(crate) async fn merged_vault_search(
    requests: &BusRpcContext,
    vault: Option<String>,
    text: String,
    field: Option<(String, String)>,
) -> Result<Vec<VaultKnowledge>, KnowledgeError> {
    let request = |mode, query, filters| SearchKnowledgeInput {
        vault: vault.clone(),
        mode,
        request: VaultSearchKnowledgeRequest {
            query,
            filters,
            limit: 100,
        },
    };
    if let Some((key, value)) = field {
        let mut filters = VaultKnowledgeFilters::default();
        let mut map = Map::new();
        map.insert(key, Value::String(value));
        filters.frontmatter = Some(map);
        let output =
            dispatch_search_knowledge(requests, request(SearchMode::FrontMatter, String::new(), filters)).await?;
        return Ok(output
            .0
            .results
            .into_iter()
            .map(|hit| hit.knowledge)
            .collect());
    }
    let (similar, full) = tokio::join!(
        dispatch_search_knowledge(
            requests,
            request(SearchMode::Similarity, text.clone(), VaultKnowledgeFilters::default())
        ),
        dispatch_search_knowledge(
            requests,
            request(SearchMode::FullText, text, VaultKnowledgeFilters::default())
        ),
    );
    let mut seen = HashSet::new();
    Ok(similar?
        .0
        .results
        .into_iter()
        .chain(full?.0.results)
        .map(|hit| hit.knowledge)
        .filter(|knowledge| seen.insert(knowledge.path.clone()))
        .collect())
}
