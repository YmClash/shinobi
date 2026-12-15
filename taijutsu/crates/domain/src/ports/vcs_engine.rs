//! Port: VcsEngine — Contrat d'interaction avec le moteur de versioning.
//!
//! Ce trait abstrait le moteur VCS sous-jacent (Jujutsu / jj-lib).
//! L'adaptateur concret dans infrastructure/ implémente un Anti-Corruption Layer
//! pour absorber les évolutions de l'API jj-lib tout en maintenant
//! un contrat stable pour les use cases.
//!
//! ## Multi-Tenant (Phase 10A)
//! Toutes les méthodes prennent un `repo_id: &Uuid` pour identifier
//! le workspace VCS cible. Le `JujutsuEngine` maintient un registre
//! `DashMap<Uuid, Arc<Mutex<WorkspaceHandle>>>` pour la concurrence par-repo.
//!
//! ## Explorer (Phase 6)
//! Trois nouvelles méthodes en lecture seule pour naviguer l'arborescence :
//! `list_tree`, `read_blob`, `list_refs`.

use async_trait::async_trait;
use uuid::Uuid;

use crate::entities::content_id::ContentId;
use crate::errors::DomainError;

// ── Types Phase 6 — Explorateur de Code ──────────────────────────────

/// Type d'une entrée dans l'arborescence du dépôt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    /// Fichier source.
    File,
    /// Répertoire (virtuel — reconstruit depuis la liste plate de jj).
    Directory,
}

/// Entrée d'arborescence : fichier ou répertoire à un chemin donné.
#[derive(Debug, Clone)]
pub struct TreeEntry {
    /// Nom court de l'entrée (ex: `"main.rs"`, `"src"`).
    pub name: String,
    /// Chemin complet relatif à la racine du dépôt (ex: `"src/main.rs"`).
    pub path: String,
    /// Type de l'entrée.
    pub kind: EntryKind,
    /// Taille en octets — `Some` pour les fichiers, `None` pour les dossiers.
    pub size: Option<u64>,
}

/// Type d'une référence Git (branche ou tag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Tag,
}

/// Référence Git — bookmark jj ou tag.
#[derive(Debug, Clone)]
pub struct RefInfo {
    /// Nom court (ex: `"main"`, `"feature/auth"`, `"v1.0.0"`).
    pub name: String,
    /// SHA-1 du commit pointé (40 hex chars).
    pub target: String,
    /// Type (branche ou tag).
    pub kind: RefKind,
}

/// Métadonnées minimales d'un commit (Phase 42-pre-Fix).
///
/// Utilisé pour persister une `Operation` après un merge serveur
/// (qui ne passe pas par le Sync Hook post-push).
#[derive(Debug, Clone, Default)]
pub struct CommitMeta {
    /// Message du commit.
    pub description: String,
    /// SHA-1 hex des parents Git (sans le root commit jj).
    pub parent_commit_ids: Vec<String>,
}

// ── Trait VcsEngine ───────────────────────────────────────────────────

/// Contrat d'interaction avec le moteur VCS.
///
/// Conçu comme un Anti-Corruption Layer : l'interface reste stable
/// même si l'API jj-lib évolue entre les versions.
///
/// ## Isolation Multi-Tenant
/// Chaque `repo_id` correspond à un workspace physique isolé
/// dans `{workspace_root}/{repo_id}/.jj`. Les verrous sont par-repo,
/// pas globaux — deux acteurs peuvent commiter dans des dépôts
/// différents en parallèle sans contention.
#[async_trait]
pub trait VcsEngine: Send + Sync {
    /// Initialise un nouveau workspace VCS pour un dépôt donné.
    /// Le chemin physique est dérivé de `owner_id` et `repo_id` :
    /// `{workspace_root}/{owner_id}/{repo_id}/`
    ///
    /// ## Multi-Tenant (Phase 21)
    /// L'`owner_id` est utilisé pour l'isolation physique par propriétaire.
    /// Les UUIDs sont utilisés (pas les handles) pour éviter les migrations
    /// physiques lors des renommages de comptes.
    async fn init_workspace(&self, owner_id: &Uuid, repo_id: &Uuid) -> Result<(), DomainError>;

    /// Enregistre une opération dans le graphe de versioning d'un dépôt.
    /// Retourne le CID du contenu associé.
    ///
    /// `files` : liste de (chemin relatif, contenu bytes) à écrire dans le tree.
    /// Si la slice est vide, un empty_tree est utilisé (commit de métadonnées).
    async fn create_operation(
        &self,
        repo_id: &Uuid,
        description: &str,
        parent_ids: &[String],
        files: &[(String, Vec<u8>)],
    ) -> Result<ContentId, DomainError>;

    /// Résout la tête courante du graphe (HEAD) d'un dépôt.
    async fn resolve_head(&self, repo_id: &Uuid) -> Result<Option<ContentId>, DomainError>;

    /// Liste les changements depuis une opération donnée dans un dépôt.
    async fn diff_since(&self, repo_id: &Uuid, content_id: &ContentId) -> Result<Vec<String>, DomainError>;

    /// Phase 42-pre-Fix — Resynchronise le graphe jj avec les refs Git
    /// écrites directement dans le store (ex : branche shadow poussée par
    /// le Kage Bunshin). Sans cet import, jj ignore la nouvelle branche.
    ///
    /// Implémentation par défaut no-op (mocks de test).
    async fn import_git_refs(&self, _repo_id: &Uuid) -> Result<(), DomainError> {
        Ok(())
    }

    /// Phase 42-pre-Fix — Supprime une branche (`refs/heads/<branch>`).
    ///
    /// Retourne `Ok(true)` si la branche existait et a été supprimée,
    /// `Ok(false)` si elle était absente. Implémentation par défaut :
    /// `Ok(false)` (mocks de test).
    async fn delete_branch(&self, _repo_id: &Uuid, _branch: &str) -> Result<bool, DomainError> {
        Ok(false)
    }

    /// Phase 42-pre-Fix — Lit la description et les parents d'un commit.
    ///
    /// `Ok(None)` si non supporté (implémentation par défaut, mocks).
    async fn commit_meta(
        &self,
        _repo_id: &Uuid,
        _commit_id: &str,
    ) -> Result<Option<CommitMeta>, DomainError> {
        Ok(None)
    }

    // ── Phase 6 — Explorateur de Code ────────────────────────────────

    /// Liste les entrées d'un répertoire à une révision donnée.
    ///
    /// `revision` : nom de bookmark (`"main"`) ou SHA-1 40 hex chars.
    /// `path` : chemin relatif (`""` pour la racine, `"src"` pour un sous-dossier).
    ///
    /// ## Comportement
    /// - Si `path` pointe vers un **répertoire** → retourne `Vec<TreeEntry>`
    /// - Si `path` pointe vers un **fichier** → retourne `Err(DomainError::IsFile)`
    ///   (signal au handler pour basculer vers `read_blob`)
    /// - Si `path` n'existe pas → retourne `Err(DomainError::CommitNotFound)`
    ///   ou `Err(DomainError::VcsError)`
    async fn list_tree(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
    ) -> Result<Vec<TreeEntry>, DomainError>;

    /// Retourne le contenu brut d'un fichier à une révision donnée.
    ///
    /// `revision` : nom de bookmark ou SHA-1 40 hex chars.
    /// `path` : chemin complet du fichier (ex: `"src/main.rs"`).
    async fn read_blob(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
    ) -> Result<Vec<u8>, DomainError>;

    /// Phase P5 — Retourne le contenu brut d'un fichier plafonné à `max_bytes` octets.
    ///
    /// Retourne `DomainError::PayloadTooLarge` si le fichier dépasse `max_bytes`
    /// sans charger la totalité en RAM côté implémentation réelle.
    /// Implémentation par défaut rétro-compatible pour les mocks de test.
    async fn read_blob_limited(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, DomainError> {
        let content = self.read_blob(repo_id, revision, path).await?;
        if content.len() as u64 > max_bytes {
            return Err(DomainError::PayloadTooLarge { max_bytes });
        }
        Ok(content)
    }

    /// Liste toutes les branches (bookmarks jj) et tags du dépôt.
    ///
    /// Combine les bookmarks locaux jj (issus de `import_refs` post-push)
    /// et les refs Git du bare repo (loose refs + packed-refs).
    async fn list_refs(&self, repo_id: &Uuid) -> Result<Vec<RefInfo>, DomainError>;

    // ── Phase 17 — Diff Colorisé ────────────────────────────────────

    /// Calcule le diff ligne par ligne entre un commit et son parent.
    ///
    /// Pour chaque fichier modifié, retourne les hunks avec les lignes
    /// `Add`, `Remove` et `Context` — prêts pour l'affichage GitHub-style.
    ///
    /// Utilise la crate `similar` pour le calcul du diff textuel.
    ///
    /// ## Comportement
    /// - Commit avec parent → diff vs parent
    /// - Commit sans parent (root) → diff vs empty tree (tous les fichiers = Added)
    /// - Fichiers binaires → status `Binary`, pas de hunks
    /// - Fichiers >1000 lignes de diff → flag `too_large: true`
    async fn diff_content(
        &self,
        repo_id: &Uuid,
        content_id: &ContentId,
    ) -> Result<Vec<FileDiff>, DomainError>;

    // ── Phase 26A — Merge Requests (Le Katana Croisé) ────────────────────

    /// Vérifie si un fast-forward est possible entre deux branches.
    ///
    /// Retourne `true` si `target_ref` est un ancêtre de `source_ref`
    /// (i.e., la branche cible peut être avancée directement vers la source).
    async fn can_fast_forward(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
    ) -> Result<bool, DomainError>;

    /// Exécute un fast-forward merge : avance le bookmark de `target_ref`
    /// vers le commit pointé par `source_ref`.
    ///
    /// ## Pré-conditions
    /// - `can_fast_forward()` doit retourner `true`
    /// - Le bookmark `target_ref` doit exister
    async fn merge_fast_forward(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
    ) -> Result<ContentId, DomainError>;

    /// Exécute un squash merge : crée un nouveau commit unique contenant
    /// tous les changements de `source_ref` par rapport à `target_ref`,
    /// avec le message fourni, puis avance `target_ref` vers ce nouveau commit.
    async fn squash_merge(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
        message: &str,
    ) -> Result<ContentId, DomainError>;

    // ── Phase 37B — Fork Local (Le Dédoublement) ────────────────

    /// Clone un workspace VCS d'un dépôt source vers un dépôt cible.
    ///
    /// Effectue une copie physique complète du répertoire du workspace
    /// (incluant `.jj/` et le bare Git repo) dans un `spawn_blocking`
    /// pour ne pas bloquer le runtime Tokio.
    ///
    /// ## V1 — Dumb Copy
    /// Copie récursive complète. Future V2 : Git Alternates ou CoW (reflink).
    async fn clone_workspace(
        &self,
        source_owner_id: &Uuid,
        source_repo_id: &Uuid,
        target_owner_id: &Uuid,
        target_repo_id: &Uuid,
    ) -> Result<(), DomainError>;

    /// Calcule le diff entre le merge-base (ancêtre commun) et la branche source.
    ///
    /// C'est la bonne façon de calculer le diff d'une MR :
    /// **merge-base → source** (pas source → target directement), sinon les
    /// commits récents de `main` apparaîtraient en négatif.
    async fn diff_merge_base(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
    ) -> Result<Vec<FileDiff>, DomainError>;

    // ── Phase 37E — Le Trou de Ver Git (Cross-Repo MR) ──────────────

    /// Importe les objets Git d'un fork (source) dans le parent (target)
    /// en ajoutant le fork comme Git remote temporaire, puis fetch.
    ///
    /// Après cette opération, les refs du fork sont accessibles
    /// dans le parent sous `refs/remotes/fork-{source_repo_id}/{branch}`.
    ///
    /// ## Git sous le capot
    /// 1. `git remote add fork-{id} {fork_git_path}` (si pas déjà ajouté)
    /// 2. `git fetch fork-{id}`
    /// 3. Les refs sont maintenant visibles dans le parent
    ///
    /// ## Performance
    /// Le fetch local entre deux dossiers sur le même disque dur utilise
    /// des hardlinks — instantané et quasi-zero espace disque.
    async fn fetch_fork_refs(
        &self,
        parent_repo_id: &Uuid,
        source_repo_id: &Uuid,
    ) -> Result<(), DomainError>;

    /// Nettoyage post-merge/close : supprime le remote temporaire et ses refs.
    ///
    /// Exécute `git remote remove fork-{source_repo_id}` sur le bare Git
    /// du parent, ce qui supprime automatiquement les refs fetchées
    /// sous `refs/remotes/fork-{id}/*`.
    ///
    /// ## Idempotent
    /// Si le remote n'existe pas (déjà nettoyé), retourne Ok silencieusement.
    async fn cleanup_fork_remote(
        &self,
        parent_repo_id: &Uuid,
        source_repo_id: &Uuid,
    ) -> Result<(), DomainError>;
}

// ── Phase 17 — Types de Diff Colorisé ────────────────────────────────

/// Status d'un fichier dans le diff.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffStatus {
    /// Fichier ajouté (n'existait pas dans le parent).
    Added,
    /// Fichier modifié (contenu différent du parent).
    Modified,
    /// Fichier supprimé (présent dans le parent, absent dans le commit).
    Deleted,
}

/// Type d'une ligne dans un hunk de diff.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffLineKind {
    /// Ligne ajoutée (+).
    Add,
    /// Ligne supprimée (-).
    Remove,
    /// Ligne de contexte (inchangée).
    Context,
}

/// Une ligne individuelle dans un hunk de diff.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DiffLine {
    /// Type de la ligne (add, remove, context).
    pub kind: DiffLineKind,
    /// Contenu textuel de la ligne.
    pub content: String,
    /// Numéro de ligne dans le fichier original (avant). `None` pour les lignes ajoutées.
    pub old_line: Option<u32>,
    /// Numéro de ligne dans le fichier modifié (après). `None` pour les lignes supprimées.
    pub new_line: Option<u32>,
}

/// Un bloc contigu de changements dans un fichier.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DiffHunk {
    /// En-tête du hunk (ex: `"@@ -1,5 +1,7 @@"`).
    pub header: String,
    /// Lignes du hunk (add, remove, context).
    pub lines: Vec<DiffLine>,
}

/// Diff complet d'un fichier individuel.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FileDiff {
    /// Chemin du fichier (relatif à la racine du dépôt).
    pub path: String,
    /// Status du fichier dans le diff (added, modified, deleted).
    pub status: DiffStatus,
    /// Hunks de diff (blocs de changements).
    /// Vide si `too_large` est `true` ou si le fichier est binaire.
    pub hunks: Vec<DiffHunk>,
    /// Nombre de lignes ajoutées.
    pub additions: u32,
    /// Nombre de lignes supprimées.
    pub deletions: u32,
    /// `true` si le diff dépasse 1000 lignes — protection du DOM navigateur.
    pub too_large: bool,
}

