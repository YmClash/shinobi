//! Port: ChunkRepository — Contrat de persistence des fragments sémantiques.
//!
//! Ce trait donne une **mémoire permanente** à l'agent IA Tensai.
//! Les fragments sont persistés dans PostgreSQL et interrogeables
//! par opération, fichier, nom de symbole, ou **similarité sémantique** (RAG).
//!
//! ## Pattern Hexagonal
//! Le domaine ne connaît PAS le crate `tensai` (pas de dépendance cyclique).
//! Il définit `StoredChunk` comme entité de persistence.
//! La couche application convertit `tensai::SemanticChunk` → `StoredChunk`.
//!
//! ## Phase 7A — Évolution Vectorielle
//! Chaque `StoredChunk` peut désormais porter un vecteur d'embedding
//! (256 dimensions, Nomic-Embed-Text-v1.5 Matryoshka) permettant
//! la recherche par similarité cosinus via pgvector.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::DomainError;

/// Fragment sémantique persisté — entité du domaine.
///
/// Miroir simplifié de `tensai::SemanticChunk`, utilisé pour la
/// persistence sans créer de dépendance cyclique domain ↔ tensai.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredChunk {
    /// Type du fragment (ex: "function", "struct", "trait").
    pub kind: String,
    /// Nom du symbole (ex: "create_operation", "User"). Nullable.
    pub name: Option<String>,
    /// Contenu brut du fragment.
    pub content: String,
    /// Ligne de début dans le fichier source (1-indexed).
    pub start_line: usize,
    /// Ligne de fin dans le fichier source (1-indexed).
    pub end_line: usize,
    /// Chemin du fichier source.
    pub file_path: String,
    /// Langage du fichier source (ex: "rust").
    pub language: String,
    /// Vecteur d'embedding (Phase 7A — Nomic 256d Matryoshka).
    /// `None` si le chunk a été créé avant Phase 7A ou si l'embedding
    /// est désactivé.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<f32>>,
}

/// Résultat de recherche par similarité sémantique.
///
/// Contient le chunk trouvé et son score de similarité cosinus
/// (0.0 = aucune similarité, 1.0 = identique).
#[derive(Debug, Clone)]
pub struct SimilarChunk {
    /// Le fragment sémantique trouvé.
    pub chunk: StoredChunk,
    /// Score de similarité cosinus (0.0 à 1.0).
    pub similarity: f32,
}

/// Contrat de persistence pour les fragments sémantiques (Mémoire IA).
///
/// Implémenté par `PostgresChunkRepository` dans la couche infrastructure.
///
/// ## Insertion
/// `save_chunks()` accepte un slice de chunks pour insertion batch.
/// L'adaptateur utilise `UNNEST` de PostgreSQL pour une performance optimale.
///
/// ## Queries
/// Toutes les queries utilisent des index dédiés pour des lookups rapides.
///
/// ## Recherche Sémantique (Phase 7A)
/// `search_similar()` utilise pgvector (index HNSW) pour trouver les chunks
/// les plus proches d'un vecteur d'embedding par similarité cosinus.
#[async_trait]
pub trait ChunkRepository: Send + Sync {
    /// Persiste un lot de chunks sémantiques pour une opération.
    ///
    /// Insertion batch atomique : soit tous les chunks sont insérés,
    /// soit aucun (transaction implicite PostgreSQL).
    /// Retourne le nombre de chunks insérés.
    async fn save_chunks(
        &self,
        operation_id: &Uuid,
        chunks: &[StoredChunk],
    ) -> Result<usize, DomainError>;

    /// Récupère tous les chunks d'une opération.
    ///
    /// Utilise l'index `idx_chunks_operation`.
    async fn find_by_operation(
        &self,
        operation_id: &Uuid,
    ) -> Result<Vec<StoredChunk>, DomainError>;

    /// Récupère les chunks d'un fichier spécifique dans une opération.
    ///
    /// Utilise les index `idx_chunks_operation` + `idx_chunks_file_path`.
    async fn find_by_file(
        &self,
        operation_id: &Uuid,
        file_path: &str,
    ) -> Result<Vec<StoredChunk>, DomainError>;

    /// Recherche les chunks par nom de symbole (fonction, struct, etc.).
    ///
    /// Utilise l'index partiel `idx_chunks_name` (WHERE name IS NOT NULL).
    async fn find_by_name(
        &self,
        name: &str,
    ) -> Result<Vec<StoredChunk>, DomainError>;

    /// Phase 42-pre V2 (3A) — Recherche par nom de symbole filtrée aux dépôts
    /// accessibles par `actor_ids` (dépôts publics ou dépôts privés dont l'acteur
    /// ou son parent humain est owner/collaborateur). Défaut **Fail-Closed**.
    async fn find_by_name_visible(
        &self,
        _name: &str,
        _actor_ids: &[Uuid],
    ) -> Result<Vec<StoredChunk>, DomainError> {
        Ok(Vec::new())
    }

    /// Compte le nombre total de chunks pour une opération.
    async fn count_by_operation(
        &self,
        operation_id: &Uuid,
    ) -> Result<usize, DomainError>;

    /// Recherche les chunks les plus similaires par embedding vectoriel.
    ///
    /// Utilise l'index HNSW pgvector pour une recherche O(log n)
    /// par similarité cosinus. Seuls les chunks avec embedding sont considérés.
    ///
    /// # Arguments
    /// - `embedding` : vecteur de requête (même dimension que les chunks stockés)
    /// - `limit` : nombre maximum de résultats
    /// - `threshold` : score minimum de similarité (0.0 à 1.0)
    async fn search_similar(
        &self,
        embedding: &[f32],
        limit: usize,
        threshold: f32,
    ) -> Result<Vec<SimilarChunk>, DomainError>;

    /// Phase 42-pre V2 (3A) — Recherche sémantique filtrée aux dépôts accessibles
    /// par `actor_ids` (publics + privés dont l'acteur/parent est membre).
    /// Défaut **Fail-Closed**.
    async fn search_similar_visible(
        &self,
        _embedding: &[f32],
        _limit: usize,
        _threshold: f32,
        _actor_ids: &[Uuid],
    ) -> Result<Vec<SimilarChunk>, DomainError> {
        Ok(Vec::new())
    }

    /// Recherche par similarité **limitée à un dépôt** (Phase 42 — Privacy Shield).
    ///
    /// Utilisée par Sensei : seuls les fragments du dépôt courant peuvent
    /// être injectés dans un prompt (aucune fuite inter-dépôts vers un LLM).
    ///
    /// Implémentation par défaut **Fail-Closed** : aucun fragment plutôt
    /// qu'un repli silencieux sur la recherche globale.
    async fn search_similar_in_repository(
        &self,
        _repository_id: &Uuid,
        _embedding: &[f32],
        _limit: usize,
        _threshold: f32,
    ) -> Result<Vec<SimilarChunk>, DomainError> {
        Ok(Vec::new())
    }

    /// Supprime tous les chunks d'une opération.
    ///
    /// Utilisé pour garantir l'idempotence : avant de ré-analyser une opération
    /// (backfill ou message Kafka rejoué), on supprime les chunks existants
    /// pour éviter les doublons (`gen_random_uuid()` produirait des doublons sinon).
    ///
    /// Retourne le nombre de chunks supprimés.
    async fn delete_by_operation(
        &self,
        operation_id: &Uuid,
    ) -> Result<usize, DomainError>;
}
