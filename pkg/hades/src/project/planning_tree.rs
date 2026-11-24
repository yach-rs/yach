use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::actor::Actor;
use super::instructions::{ProjectText, confined, read_text};
use super::types::ProjectError;

const BASE: &str = "docs/product/planning";
const ENTRY_LIMIT: usize = 500;
const DESIGN_LIMIT: usize = 200;

/// A bounded planning inventory.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PlanningTree {
    pub stages: Vec<PlanningStage>,
    pub truncated: bool,
}
/// A real stage directory and its PRD directories.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PlanningStage {
    pub name: String,
    pub label: String,
    pub prds: Vec<PlanningPrd>,
}
/// A PRD directory with its available document and designs.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PlanningPrd {
    pub path: PathBuf,
    pub has_prd: bool,
    pub title: Option<String>,
    pub designs: Vec<PathBuf>,
    pub designs_truncated: bool,
}

fn entries(path: &Path, limit: usize) -> Result<(Vec<std::fs::DirEntry>, bool), ProjectError> {
    let iter = match std::fs::read_dir(path) {
        Ok(iter) => iter,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), false)),
        Err(error) => return Err(error.into()),
    };
    let mut entries = iter.take(limit + 1).collect::<Result<Vec<_>, _>>()?;
    let truncated = entries.len() > limit;
    entries.truncate(limit);
    entries.sort_by_key(|entry| entry.file_name());
    Ok((entries, truncated))
}

#[derive(Deserialize)]
struct Title {
    title: Option<String>,
}

fn title(text: &str) -> Option<String> {
    if let Some(heading) = text.lines().find_map(|line| line.strip_prefix("# ")) {
        return Some(heading.trim().to_owned());
    }
    let rest = text.strip_prefix("---\n")?;
    let (yaml, _) = rest.split_once("\n---")?;
    yaml_serde::from_str::<Title>(yaml).ok()?.title
}

pub(super) fn scan(root: &Path) -> Result<PlanningTree, ProjectError> {
    let base = confined(root, Path::new(BASE))?;
    let (stages, mut truncated) = entries(&base, ENTRY_LIMIT)?;
    let mut result = Vec::new();
    let mut remaining = ENTRY_LIMIT;
    for stage in stages {
        let relative = Path::new(BASE).join(stage.file_name());
        let stage_path = confined(root, &relative)?;
        if !stage_path.is_dir() {
            continue;
        }
        let name = stage
            .file_name()
            .into_string()
            .map_err(|_| ProjectError::InvalidRootEncoding)?;
        let label = name
            .split_once('.')
            .filter(|(prefix, _)| prefix.chars().all(|c| c.is_ascii_digit()))
            .map_or(name.as_str(), |(_, label)| label)
            .to_owned();
        let (prds, cut) = entries(&stage_path, remaining)?;
        truncated |= cut;
        remaining = remaining.saturating_sub(prds.len());
        let mut items = Vec::new();
        for prd in prds {
            let path = relative.join(prd.file_name());
            if !confined(root, &path)?.is_dir() {
                continue;
            }
            let doc = path.join("prd.md");
            let has_prd = confined(root, &doc)?.is_file();
            let title = if has_prd {
                title(&read_text(root, &doc)?.text)
            } else {
                None
            };
            let designs_path = path.join("designs");
            let (designs, designs_truncated) = entries(&confined(root, &designs_path)?, DESIGN_LIMIT)?;
            let mut images = Vec::new();
            for design in designs {
                let image = designs_path.join(design.file_name());
                let target = confined(root, &image)?;
                if target.is_file()
                    && image
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| {
                            ["png", "jpg", "jpeg", "webp", "gif"]
                                .iter()
                                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                        })
                {
                    images.push(image);
                }
            }
            items.push(PlanningPrd {
                path,
                has_prd,
                title,
                designs: images,
                designs_truncated,
            });
        }
        result.push(PlanningStage {
            name,
            label,
            prds: items,
        });
    }
    Ok(PlanningTree {
        stages: result,
        truncated,
    })
}

impl Actor {
    pub(super) async fn planning_tree(&self, id: &str) -> Result<PlanningTree, ProjectError> {
        let root = self.context_root(id).await?;
        tokio::task::spawn_blocking(move || scan(&root))
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?
    }

    pub(super) async fn planning_doc(&self, id: &str, path: PathBuf) -> Result<ProjectText, ProjectError> {
        let root = self.context_root(id).await?;
        tokio::task::spawn_blocking(move || {
            let prefix = Path::new(BASE);
            let rest = path
                .strip_prefix(prefix)
                .map_err(|_| ProjectError::InvalidContextPath)?;
            if rest.components().count() != 3 || rest.file_name().and_then(|name| name.to_str()) != Some("prd.md") {
                return Err(ProjectError::InvalidContextPath);
            }
            read_text(&root, &path)
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
    }
}
