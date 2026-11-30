# Fall back to Direct Read when a Shadow Copy can't be created

Creating a VSS Shadow Copy requires administrator privileges. When it fails for any reason (not elevated, VSS service disabled, an unsupported Volume such as a network share) `auto_backup_gui` logs a warning and reads that Volume directly instead of failing the whole backup.

We chose fail-soft over fail-hard because a backup that misses locked files is better than no backup at all — Task Scheduler tasks are easily set up without "Run with highest privileges", and refusing to run there would silently stop backups entirely. The tradeoff is that a task which is never run elevated will never actually benefit from VSS, with only the log line as a signal; the `auto_backup_gui.log` entry ("VSS unavailable ...; falling back to direct read") is the intended way to notice this, the settings screen shows whether the app is running elevated, and the README calls out enabling "Run with highest privileges" in Task Scheduler.
