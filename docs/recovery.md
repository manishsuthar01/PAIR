# PAIR Post-Uninstall Recovery Guide

If you uninstall PAIR while one or more applications are still connected, your direct local-model settings remain intact and continue working.

PAIR also preserves private per-user backups and its SQLite journal in:

```text
%LOCALAPPDATA%\PAIR\
├── pair.db
└── backups\
    ├── <backup_id>.bin     (exact pre-PAIR configuration bytes)
    └── <backup_id>.exists  ("1" if the file originally existed, "0" if PAIR created it)
```

## Manual restoration steps

1. **Before uninstalling (recommended):** Open PAIR and click **Disconnect & Restore** for each configured app.
2. **After uninstalling:**
   - **OpenCode** (`%USERPROFILE%\.config\opencode\opencode.json` or `.jsonc`): remove or restore the top-level `"model"` field.
   - **Claude Code** (`%USERPROFILE%\.claude\settings.json`): restore `"model"` and remove or restore `"ANTHROPIC_BASE_URL"` and `"ANTHROPIC_AUTH_TOKEN"` inside `"env"`.
   - **Cline** (`%APPDATA%\Code\User\globalStorage\saoudrizwan.claude-dev\settings\cline_pair_config.json`): remove or restore `"apiProvider"`, `"ollamaBaseUrl"`, `"ollamaModelId"`, `"openAiBaseUrl"`, and `"openAiModelId"`.
3. **Using the exact pre-PAIR backup:** Check the `connections` table in `%LOCALAPPDATA%\PAIR\pair.db` for `baseline_backup_id` and `baseline_existed`:
   - If `baseline_existed = 0`: delete the PAIR-created config file.
   - If `baseline_existed = 1`: copy `%LOCALAPPDATA%\PAIR\backups\<baseline_backup_id>.bin` back over the target config file (or merge your owned fields if you edited unrelated settings later).
