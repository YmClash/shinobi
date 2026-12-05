//! Phase D5 — Fichiers liés au diff, partagés par le Swarm et l'Oracle (ANBU) 🔗
//!
//! Factorise la lecture des fichiers « liés » (modules déclarés, imports
//! relatifs, tests voisins) introduite en Phase 43-D pour le Swarm, afin que
//! l'Oracle profite du même contexte enrichi et ne conclue plus à l'absence
//! de tests situés hors du commit (faux positif constaté sur MR #9).
//!
//! Les candidats sont calculés par la fonction **pure**
//! [`related_candidates`] ; ce module ne fait que les sonder via le port
//! [`VcsEngine`]. Les candidats absents, vides, binaires ou trop gros sont
//! ignorés silencieusement.

use std::collections::HashSet;

use uuid::Uuid;

use domain::ports::vcs_engine::VcsEngine;

use super::swarm_prompts::{related_candidates, SourceFile, MAX_RELATED_FILES};
use super::text_budget::MAX_FILE_BYTES_EXTERNAL;

/// Taille brute maximale d'un fichier lié lu (le budget du prompt tronque ensuite).
pub const MAX_RELATED_FILE_BYTES: usize = MAX_FILE_BYTES_EXTERNAL * 4;

/// Lit au plus [`MAX_RELATED_FILES`] fichiers liés aux `sources`, à la révision donnée.
///
/// `exclude` : chemins déjà fournis (diff, fichiers complets) — jamais relus.
pub async fn read_related_files(
    vcs: &dyn VcsEngine,
    repository_id: &Uuid,
    revision: &str,
    sources: &[SourceFile],
    exclude: &HashSet<String>,
) -> Vec<SourceFile> {
    let mut out = Vec::new();
    for path in related_candidates(sources, exclude) {
        if out.len() >= MAX_RELATED_FILES {
            break;
        }
        match vcs.read_blob(repository_id, revision, &path).await {
            Ok(bytes) if !bytes.is_empty() && bytes.len() <= MAX_RELATED_FILE_BYTES && !bytes.contains(&0) => {
                out.push(SourceFile { path, content: String::from_utf8_lossy(&bytes).into_owned() });
            }
            _ => {} // absent, vide, binaire ou énorme
        }
    }
    out
}

