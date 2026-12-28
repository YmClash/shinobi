//! Use Case: CreateServiceAccount — Provisionnement d'un Service Account IA (Phase 25 / D9-fix).
//!
//! ## Flow
//! 1. Vérifier que le parent existe et est de type Human
//! 2. Valider le nom court et scoper le handle global en `{parent.handle}-{nom}` (Phase D9-fix)
//! 3. Vérifier la liste noire de noms réservés (dans `scope_service_account_handle`)
//! 4. Vérifier l'unicité du handle scopé dans le namespace universel
//! 5. Créer l'Actor avec actor_type = AiAgent, parent_id = parent_actor_id
//! 6. Générer un PAT (auth_service.generate_pat())
//! 7. Stocker le hash dans credentials (type api_key)
//! 8. Retourner le bot + token en clair (unique affichage)

use std::sync::Arc;

use tracing::{info, instrument};
use uuid::Uuid;

use domain::entities::actor::{scope_service_account_handle, Actor};
use domain::errors::DomainError;
use domain::ports::actor_repository::ActorRepository;
use domain::ports::auth_service::AuthService;

// ── Commande ──────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct CreateServiceAccountCommand {
    /// L'humain créateur (extrait du JWT).
    pub parent_actor_id: Uuid,
    /// Handle unique du bot (ex: "ymclash-oracle-bot").
    pub handle: String,
    /// Nom d'affichage (ex: "Oracle Bot de ymclash").
    pub display_name: String,
    /// Label optionnel du PAT initial.
    pub label: Option<String>,
}

// ── Résultat ──────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct CreateServiceAccountResult {
    /// Le bot créé.
    pub actor: Actor,
    /// PAT en clair — affiché **une seule fois** à l'utilisateur.
    pub raw_token: String,
}

// ── Use Case ──────────────────────────────────────────────────────────

pub struct CreateServiceAccountUseCase {
    actor_repo: Arc<dyn ActorRepository>,
    auth_service: Arc<dyn AuthService>,
}

impl CreateServiceAccountUseCase {
    pub fn new(
        actor_repo: Arc<dyn ActorRepository>,
        auth_service: Arc<dyn AuthService>,
    ) -> Self {
        Self {
            actor_repo,
            auth_service,
        }
    }

    #[instrument(skip(self), fields(parent_id = %cmd.parent_actor_id, handle = %cmd.handle))]
    pub async fn execute(
        &self,
        cmd: CreateServiceAccountCommand,
    ) -> Result<CreateServiceAccountResult, DomainError> {
        // 1. Vérifier que le parent existe et est de type Human
        let parent = self
            .actor_repo
            .find_by_id(&cmd.parent_actor_id)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "Actor",
                id: cmd.parent_actor_id,
            })?;

        if !parent.is_human() {
            return Err(DomainError::BusinessRule(
                "Seul un acteur humain peut créer un Service Account. \
                 Les bots ne peuvent pas créer d'autres bots."
                    .to_string(),
            ));
        }

        // 2-3. Valider et scoper le handle en `{parent.handle}-{nom}` (Phase D9-fix)
        let scoped_handle = scope_service_account_handle(&parent.handle, &cmd.handle)?;

        // 4. Vérifier l'unicité du handle scopé dans le namespace universel
        if let Some(existing) = self.actor_repo.find_by_handle(&scoped_handle).await? {
            if existing.parent_id == Some(cmd.parent_actor_id) {
                return Err(DomainError::Duplicate(format!(
                    "Vous avez déjà un bot '@{scoped_handle}'"
                )));
            }
            return Err(DomainError::Duplicate(format!(
                "Le handle '@{scoped_handle}' est déjà utilisé par un autre compte"
            )));
        }

        // 5. Créer l'Actor (AI Agent avec parent_id)
        let bot = Actor::new_service_account(
            &scoped_handle,
            &cmd.display_name,
            cmd.parent_actor_id,
        );
        self.actor_repo.save(&bot).await?;

        // 6. Générer un PAT
        let (raw_token, hash) = self.auth_service.generate_pat();

        // 7. Stocker le hash dans credentials (type api_key)
        let pat_label = cmd
            .label
            .unwrap_or_else(|| format!("{scoped_handle}-initial-pat"));
        self.actor_repo
            .save_credential(&bot.id, "api_key", &hash, None, Some(&pat_label))
            .await?;

        info!(
            bot_id = %bot.id,
            bot_handle = %bot.handle,
            parent_id = %cmd.parent_actor_id,
            parent_handle = %parent.handle,
            "🤖 Service Account créé — L'Acte de Naissance est signé"
        );

        // 8. Retourner le bot + token en clair
        Ok(CreateServiceAccountResult {
            actor: bot,
            raw_token,
        })
    }

    /// Liste les Service Accounts d'un acteur humain.
    #[instrument(skip(self))]
    pub async fn list(
        &self,
        parent_id: &Uuid,
    ) -> Result<Vec<Actor>, DomainError> {
        self.actor_repo.list_service_accounts(parent_id).await
    }

    /// Supprime un Service Account.
    /// Vérifie que le bot appartient bien au parent demandeur.
    #[instrument(skip(self))]
    pub async fn delete(
        &self,
        parent_id: &Uuid,
        bot_id: &Uuid,
    ) -> Result<bool, DomainError> {
        // Vérifier que le bot existe et appartient au parent
        let bot = self
            .actor_repo
            .find_by_id(bot_id)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "ServiceAccount",
                id: *bot_id,
            })?;

        if bot.parent_id != Some(*parent_id) {
            return Err(DomainError::Forbidden(
                "Ce Service Account ne vous appartient pas".to_string(),
            ));
        }

        if !bot.is_ai() {
            return Err(DomainError::BusinessRule(
                "Seuls les Service Accounts (AI Agents) peuvent être supprimés via cette route"
                    .to_string(),
            ));
        }

        let deleted = self.actor_repo.delete_service_account(bot_id).await?;

        if deleted {
            info!(
                bot_id = %bot_id,
                bot_handle = %bot.handle,
                parent_id = %parent_id,
                "🗑️ Service Account supprimé — L'Acte de Naissance est annulé"
            );
        }

        Ok(deleted)
    }
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use async_trait::async_trait;
    use domain::entities::actor::{is_reserved_handle, validate_bot_name, ActorType};
    use domain::entities::session::AuthClaims;
    use domain::ports::actor_repository::PatInfo;

    #[test]
    fn test_validate_bot_handle_valid() {
        assert!(validate_bot_name("ymclash-oracle-bot").is_ok());
        assert!(validate_bot_name("hermes_v2").is_ok());
        assert!(validate_bot_name("openclaw").is_ok());
    }

    #[test]
    fn test_validate_bot_handle_invalid() {
        assert!(validate_bot_name("").is_err()); // empty
        assert!(validate_bot_name("-bad").is_err()); // starts with dash
        assert!(validate_bot_name("bad-").is_err()); // ends with dash
        assert!(validate_bot_name("BAD").is_err()); // uppercase
        assert!(validate_bot_name("has space").is_err()); // space
    }

    #[test]
    fn test_reserved_handles_blocked() {
        assert!(is_reserved_handle("oracle"));
        assert!(is_reserved_handle("SYSTEM"));
        assert!(is_reserved_handle("Admin"));
        assert!(!is_reserved_handle("ymclash-oracle-bot"));
    }

    // ── Phase D9-fix — Isolation des noms de bots par créateur ──

    struct MemActors(Mutex<Vec<Actor>>);

    #[async_trait]
    impl ActorRepository for MemActors {
        async fn save(&self, actor: &Actor) -> Result<(), DomainError> {
            self.0.lock().unwrap().push(actor.clone());
            Ok(())
        }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Actor>, DomainError> {
            Ok(self.0.lock().unwrap().iter().find(|a| a.id == *id).cloned())
        }
        async fn find_by_handle(&self, handle: &str) -> Result<Option<Actor>, DomainError> {
            Ok(self.0.lock().unwrap().iter().find(|a| a.handle == handle).cloned())
        }
        async fn find_by_email(&self, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn save_credential(&self, _: &Uuid, _: &str, _: &str, _: Option<&str>, _: Option<&str>) -> Result<(), DomainError> { Ok(()) }
        async fn find_credential_hash(&self, _: &Uuid, _: &str) -> Result<Option<String>, DomainError> { Ok(None) }
        async fn find_all_credential_hashes(&self, _: &Uuid, _: &str) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
        async fn find_actor_by_credential_hash(&self, _: &str, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn find_by_github_id(&self, _: i64) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn update_github_id(&self, _: &Uuid, _: i64) -> Result<(), DomainError> { Ok(()) }
        async fn update_github_token(&self, _: &Uuid, _: &str) -> Result<(), DomainError> { Ok(()) }
        async fn get_github_token(&self, _: &Uuid) -> Result<Option<String>, DomainError> { Ok(None) }
        async fn list_pats(&self, _: &Uuid) -> Result<Vec<PatInfo>, DomainError> { Ok(vec![]) }
        async fn list_service_accounts(&self, _: &Uuid) -> Result<Vec<Actor>, DomainError> { Ok(vec![]) }
        async fn delete_service_account(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(false) }
    }

    struct DummyAuth;

    impl AuthService for DummyAuth {
        fn hash_password(&self, _: &str) -> Result<String, DomainError> { unimplemented!() }
        fn verify_password(&self, _: &str, _: &str) -> Result<bool, DomainError> { unimplemented!() }
        fn generate_jwt(&self, _: &AuthClaims) -> Result<String, DomainError> { unimplemented!() }
        fn verify_jwt(&self, _: &str) -> Result<AuthClaims, DomainError> { unimplemented!() }
        fn generate_pat(&self) -> (String, String) {
            ("shb_test_token".into(), "hash_test".into())
        }
        fn verify_pat(&self, _: &str, _: &str) -> bool { false }
        fn hash_pat_for_lookup(&self, _: &str) -> String { String::new() }
    }

    #[tokio::test]
    async fn two_users_can_create_same_short_bot_name_without_collision() {
        let naruto = Actor::new("naruto", "Naruto-Dev", ActorType::Human);
        let ymclash = Actor::new("ymclash", "YmClash", ActorType::Human);
        let uc = CreateServiceAccountUseCase::new(
            Arc::new(MemActors(Mutex::new(vec![naruto.clone(), ymclash.clone()]))),
            Arc::new(DummyAuth),
        );

        let b1 = uc
            .execute(CreateServiceAccountCommand {
                parent_actor_id: naruto.id,
                handle: "ci-bot".into(),
                display_name: "CI Bot".into(),
                label: None,
            })
            .await
            .unwrap();
        assert_eq!(b1.actor.handle, "naruto-ci-bot");

        let b2 = uc
            .execute(CreateServiceAccountCommand {
                parent_actor_id: ymclash.id,
                handle: "ci-bot".into(),
                display_name: "CI Bot".into(),
                label: None,
            })
            .await
            .unwrap();
        assert_eq!(b2.actor.handle, "ymclash-ci-bot");

        // Doublon interdit au sein du MÊME compte
        let dup = uc
            .execute(CreateServiceAccountCommand {
                parent_actor_id: naruto.id,
                handle: "ci-bot".into(),
                display_name: "Autre".into(),
                label: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(dup, DomainError::Duplicate(ref m) if m.contains("Vous avez déjà un bot")));
    }
}
