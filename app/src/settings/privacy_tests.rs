use std::cell::RefCell;
use std::rc::Rc;

use regex::Regex;
use settings::manager::SettingsEvent;
use settings::schema::SettingSchemaEntry;
use settings::{
    PrivatePreferences, PublicPreferences, Setting, SettingSurfaces, SettingsManager, SettingsMode,
};
use warp_core::features::FeatureFlag;
use warp_core::user_preferences::GetUserPreferences as _;
use warpui::{AppContext, SingletonEntity};
use warpui_extras::user_preferences::UserPreferences;
use warpui_extras::user_preferences::in_memory::InMemoryPreferences;
use warpui_extras::user_preferences::toml_backed::TomlBackedUserPreferences;

use super::{
    CustomSecretRegex, CustomSecretRegexList, HasInitializedDefaultSecretRegexes,
    IsCrashReportingEnabled, IsTelemetryEnabled, PrivacySettings, WarpDrivePrivacySettings,
    migrate_builtin_secret_regexes,
};
use crate::auth::AuthStateProvider;
use crate::terminal::model::secrets::regexes;

// Zap:上游还在这里断言 `IsCloudConversationStorageEnabled`,该设置随云端会话存储
// 一起剥离,`WarpDrivePrivacySettings` 里已无此项,故从待检列表中移除。
#[test]
fn privacy_settings_apply_to_gui_and_tui() {
    for storage_key in [
        IsTelemetryEnabled::toml_key(),
        IsCrashReportingEnabled::toml_key(),
    ] {
        let entry = inventory::iter::<SettingSchemaEntry>
            .into_iter()
            .find(|entry| entry.storage_key == storage_key)
            .unwrap_or_else(|| panic!("missing schema entry for {storage_key}"));
        let surfaces = (entry.surfaces_fn)();

        assert_eq!(surfaces, SettingSurfaces::ALL, "{storage_key}");
        assert!(surfaces.includes(SettingsMode::Gui), "{storage_key}");
        assert!(surfaces.includes(SettingsMode::Tui), "{storage_key}");
    }
}

fn secret_rule(pattern: &str, name: &str) -> CustomSecretRegex {
    CustomSecretRegex {
        pattern: Regex::new(pattern).unwrap(),
        name: Some(name.to_owned()),
    }
}

#[test]
fn builtin_secret_regex_migration_updates_exact_defaults_once() {
    let legacy = vec![
        secret_rule(r"\bsk-[a-zA-Z0-9]{48}\b", "OpenAI API Key"),
        secret_rule(
            r"\bsk-ant-api\d{0,2}-[a-zA-Z0-9\-]{80,120}\b",
            "Anthropic API Key",
        ),
        secret_rule(r"\bsk-[a-zA-Z0-9\-]{10,100}\b", "Generic SK API Key"),
    ];

    let migrated = migrate_builtin_secret_regexes(&legacy).unwrap();

    assert_eq!(
        serde_json::to_value(&migrated).unwrap(),
        serde_json::to_value(vec![
            secret_rule(regexes::OPENAI_API_KEY, "OpenAI API Key"),
            secret_rule(regexes::ANTHROPIC_API_KEY, "Anthropic API Key"),
            secret_rule(regexes::GENERIC_SK_API_KEY, "Generic SK API Key"),
        ])
        .unwrap()
    );
    assert!(migrate_builtin_secret_regexes(&migrated).is_none());
}

#[test]
fn builtin_secret_regex_migration_preserves_customized_rules() {
    let customized = vec![
        secret_rule(r"\bsk-[a-zA-Z0-9]{48}\b", "My OpenAI pattern"),
        secret_rule("private-token-[0-9]+", "Anthropic API Key"),
        CustomSecretRegex {
            pattern: Regex::new(r"\bsk-[a-zA-Z0-9\-]{10,100}\b").unwrap(),
            name: None,
        },
    ];

    assert!(migrate_builtin_secret_regexes(&customized).is_none());
}

#[test]
fn builtin_secret_regex_migration_does_not_restore_deleted_rules() {
    assert!(migrate_builtin_secret_regexes(&[]).is_none());
    assert!(migrate_builtin_secret_regexes(&[secret_rule("private-token", "Custom")]).is_none());
}

#[test]
fn builtin_secret_regex_migration_preserves_existing_replacement_name_and_position() {
    let legacy = vec![
        secret_rule(r"\bsk-[a-zA-Z0-9]{48}\b", "OpenAI API Key"),
        secret_rule("private-token", "Custom"),
        secret_rule(regexes::OPENAI_API_KEY, "My current pattern"),
        secret_rule(r"\bsk-[a-zA-Z0-9]{48}\b", "OpenAI API Key"),
    ];

    let migrated = migrate_builtin_secret_regexes(&legacy).unwrap();

    assert_eq!(
        serde_json::to_value(migrated).unwrap(),
        serde_json::to_value(vec![
            secret_rule("private-token", "Custom"),
            secret_rule(regexes::OPENAI_API_KEY, "My current pattern"),
        ])
        .unwrap()
    );
}

fn register_privacy_dependencies(ctx: &mut AppContext, public: Box<dyn UserPreferences>) {
    ctx.add_singleton_model(|_| PublicPreferences::new(public));
    ctx.add_singleton_model(|_| PrivatePreferences::new(Box::<InMemoryPreferences>::default()));
    ctx.add_singleton_model(|_| SettingsManager::default());
    ctx.add_singleton_model(|_| AuthStateProvider::new_for_test());
    WarpDrivePrivacySettings::register(ctx);
}

#[test]
fn privacy_registration_migrates_native_secret_regex_storage() {
    warpui::App::test((), |mut app| async move {
        let _guard = FeatureFlag::SettingsFile.override_enabled(false);
        app.update(|ctx| {
            register_privacy_dependencies(ctx, Box::<InMemoryPreferences>::default());
            CustomSecretRegexList::write_to_preferences(
                &vec![secret_rule(r"\bsk-[a-zA-Z0-9]{48}\b", "OpenAI API Key")],
                ctx.private_user_preferences(),
            )
            .unwrap();

            PrivacySettings::register_singleton(ctx);
        });

        app.read(|ctx| {
            let current = PrivacySettings::as_ref(ctx).user_secret_regex_list.value();
            assert_eq!(
                current,
                &vec![secret_rule(regexes::OPENAI_API_KEY, "OpenAI API Key")]
            );
            assert_eq!(
                CustomSecretRegexList::read_from_preferences(ctx.private_user_preferences()),
                Some(current.clone()),
            );
        });
    });
}

#[test]
fn privacy_registration_migrates_settings_file_before_notifying_consumers() {
    warpui::App::test((), |mut app| async move {
        let _guard = FeatureFlag::SettingsFile.override_enabled(true);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.toml");
        std::fs::write(
            &path,
            r#"
# 保留用户的其他设置与注释。
[privacy]
custom_secret_regex_list = [{ pattern = '\bsk-[a-zA-Z0-9]{48}\b', name = 'OpenAI API Key' }]
[privacy.secret_redaction]
enabled = false
secret_display_mode_setting = 'always_show'
"#,
        )
        .unwrap();
        let (preferences, error) = TomlBackedUserPreferences::new(path.clone());
        assert!(error.is_none());
        let observed = Rc::new(RefCell::new(Vec::new()));
        let observed_clone = Rc::clone(&observed);
        app.update(|ctx| {
            register_privacy_dependencies(ctx, Box::new(preferences));
            // 私有库保留不同的旧值，证明开启 SettingsFile 时迁移源来自 TOML。
            CustomSecretRegexList::write_to_preferences(
                &vec![secret_rule("native-only", "Native")],
                ctx.private_user_preferences(),
            )
            .unwrap();
            HasInitializedDefaultSecretRegexes::write_to_preferences(
                &true,
                ctx.private_user_preferences(),
            )
            .unwrap();
            ctx.subscribe_to_model(&SettingsManager::handle(ctx), move |_, event, ctx| {
                let SettingsEvent::LocalPreferencesUpdated { storage_key, .. } = event;
                if storage_key == CustomSecretRegexList::storage_key() {
                    observed_clone.borrow_mut().push(
                        PrivacySettings::as_ref(ctx)
                            .user_secret_regex_list
                            .value()
                            .clone(),
                    );
                }
            });

            PrivacySettings::register_singleton(ctx);
        });

        let expected = vec![secret_rule(regexes::OPENAI_API_KEY, "OpenAI API Key")];
        assert_eq!(*observed.borrow(), vec![expected.clone()]);
        app.read(|ctx| {
            assert_eq!(
                PrivacySettings::as_ref(ctx).user_secret_regex_list.value(),
                &expected
            );
            assert!(
                *PrivacySettings::as_ref(ctx)
                    .has_initialized_default_secret_regexes
                    .value()
            );
            assert_eq!(
                CustomSecretRegexList::read_from_preferences(ctx.private_user_preferences()),
                Some(vec![secret_rule("native-only", "Native")]),
            );
        });
        let contents = std::fs::read_to_string(&path).unwrap();
        let (reloaded, error) = TomlBackedUserPreferences::new(path.clone());
        assert!(error.is_none());
        assert_eq!(
            reloaded
                .read_value_with_hierarchy("enabled", Some("privacy.secret_redaction"))
                .unwrap(),
            Some("false".to_owned())
        );
        assert_eq!(
            reloaded
                .read_value_with_hierarchy(
                    "secret_display_mode_setting",
                    Some("privacy.secret_redaction"),
                )
                .unwrap(),
            Some(r#""always_show""#.to_owned()),
        );
        assert_eq!(
            CustomSecretRegexList::read_from_preferences(&reloaded),
            Some(expected)
        );
        app.update(|ctx| {
            let loaded = CustomSecretRegexList::new_from_storage(ctx);
            assert!(migrate_builtin_secret_regexes(loaded.value()).is_none());
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
    });
}
