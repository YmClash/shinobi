//! Adaptateur Fūinjutsu — PostgreSQL OperationRepository.
//!
//! Implémentation concrète du port `OperationRepository`
//! utilisant PostgreSQL via sqlx pour la persistence asynchrone.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use domain::entities::content_id::ContentId;
use domain::entities::operation::Operation;
use domain::errors::DomainError;
use domain::ports::repository::OperationRepository;

/// Adaptateur PostgreSQL pour la persistence des opérations.
///
/// Encapsule un pool de connexions `sqlx::PgPool`.
#[derive(Debug, Clone)]
pub struct PostgresOperationRepository {
    pool: PgPool,
}

impl PostgresOperationRepository {
    /// Construit un nouveau repository avec le pool de connexions fourni.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Reconstruit une entité `Operation` à partir d'une ligne PostgreSQL.
fn row_to_operation(row: sqlx::postgres::PgRow) -> Result<Operation, DomainError> {
    let parent_ids_json: serde_json::Value = row
        .try_get("parent_ids")
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

    let parent_ids: Vec<Uuid> = serde_json::from_value(parent_ids_json)
        .map_err(|e| DomainError::Persistence(format!("parent_ids JSON invalide: {e}")))?;

    // Phase 5: ipfs_cid est nullable — on le mappe vers Option<ContentId>
    let ipfs_content_id: Option<ContentId> = row
        .try_get::<Option<String>, _>("ipfs_cid")
        .map_err(|e| DomainError::Persistence(e.to_string()))?
        .map(ContentId::new);

    Ok(Operation {
        id: row
            .try_get("id")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        author_id: row
            .try_get("author_id")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        repository_id: row
            .try_get("repository_id")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        content_id: ContentId::new(
            row.try_get::<String, _>("content_id")
                .map_err(|e| DomainError::Persistence(e.to_string()))?,
        ),
        ipfs_content_id,
        description: row
            .try_get("description")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        parent_ids,
        created_at: row
            .try_get::<DateTime<Utc>, _>("created_at")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
    })
}

#[async_trait]
impl OperationRepository for PostgresOperationRepository {
    #[instrument(skip(self, operation), fields(operation_id = %operation.id))]
    async fn save(&self, operation: &Operation) -> Result<(), DomainError> {
        let parent_ids_json = serde_json::to_value(&operation.parent_ids)
            .map_err(|e| DomainError::Persistence(e.to_string()))?;

        sqlx::query(
            r#"
            INSERT INTO operations (id, author_id, repository_id, content_id, ipfs_cid, description, parent_ids, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(operation.id)
        .bind(operation.author_id)
        .bind(operation.repository_id)
        .bind(operation.content_id.as_str())
        .bind(operation.ipfs_content_id.as_ref().map(|cid| cid.as_str()))
        .bind(&operation.description)
        .bind(&parent_ids_json)
        .bind(operation.created_at)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            // Phase D6-fix2 : remonter une violation UNIQUE (23505) en Duplicate
            // pour que `record_merged_operations` et les courses concurrentes
            // puissent l'ignorer proprement.
            if let sqlx::Error::Database(ref db_err) = e {
                if db_err.code().as_deref() == Some("23505") {
                    return DomainError::Duplicate(format!(
                        "Operation already exists for content_id {}",
                        operation.content_id
                    ));
                }
            }
            DomainError::Persistence(e.to_string())
        })?;

        Ok(())
    }

    #[instrument(skip(self))]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Operation>, DomainError> {
        let row = sqlx::query(
            "SELECT id, author_id, repository_id, content_id, ipfs_cid, description, parent_ids, created_at \
             FROM operations WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        match row {
            Some(r) => Ok(Some(row_to_operation(r)?)),
            None => Ok(None),
        }
    }

    #[instrument(skip(self))]
    async fn find_by_content_id(
        &self,
        repo_id: &Uuid,
        content_id: &str,
    ) -> Result<Option<Operation>, DomainError> {
        let row = sqlx::query(
            "SELECT id, author_id, repository_id, content_id, ipfs_cid, description, parent_ids, created_at \
             FROM operations WHERE repository_id = $1 AND content_id = $2",
        )
        .bind(repo_id)
        .bind(content_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        match row {
            Some(r) => Ok(Some(row_to_operation(r)?)),
            None => Ok(None),
        }
    }

    #[instrument(skip(self))]
    async fn list_recent(&self, repo_id: &Uuid, limit: usize) -> Result<Vec<Operation>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, author_id, repository_id, content_id, ipfs_cid, description, parent_ids, created_at \
             FROM operations WHERE repository_id = $1 ORDER BY created_at DESC LIMIT $2",
        )
        .bind(repo_id)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        rows.into_iter().map(row_to_operation).collect()
    }

    #[instrument(skip(self))]
    async fn find_by_author(&self, author_id: &Uuid) -> Result<Vec<Operation>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, author_id, repository_id, content_id, ipfs_cid, description, parent_ids, created_at \
             FROM operations WHERE author_id = $1 ORDER BY created_at DESC",
        )
        .bind(author_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        rows.into_iter().map(row_to_operation).collect()
    }

    #[instrument(skip(self))]
    async fn count_by_repo(&self, repo_id: &Uuid) -> Result<i64, DomainError> {
        let row = sqlx::query(
            "SELECT COUNT(*) as count FROM operations WHERE repository_id = $1",
        )
        .bind(repo_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        row.try_get::<i64, _>("count")
            .map_err(|e| DomainError::Persistence(e.to_string()))
    }
}

