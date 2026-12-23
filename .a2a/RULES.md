# A2A Rules

Stack: rust

## VERIFY

```bash
cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings && shellcheck -s sh scripts/run.sh scripts/test-safe.sh && sh scripts/test-safe.sh
```

## Engineering Rules

- Keep changes small and focused; no speculative refactors.
- Never commit secrets, credentials, or generated artifacts.
- Touch only files listed in ALLOW; leave DENY untouched.
- Run the VERIFY command before reporting PASS.
- Report failures honestly with the last 3 error lines.
- Prefer existing project conventions over new ones.
- Preserve backward compatibility unless explicitly requested.

## Permanent Project Standards & Red Lines

- Zero-Ops: the human performs ZERO manual git, gh, or file edits; drive all repo, GitHub, and release operations through @A2A packets.
- Gitmoji Conventional Commits: every commit message in PRE_COMMIT and GIT MUST follow "<emoji> <type>(<scope>): <clear summary>" (e.g. ✨ feat, 🐛 fix, ♻️ refactor, 📝 docs, 🧪 test, 🔧 chore, 🔒 security).
- No host git/gh config tampering or signing bypass: NEVER modify host git or gh configuration and NEVER bypass commit/tag signing (no --no-gpg-sign, -c commit.gpgsign=false, or -c tag.gpgSign=false); respect existing host settings and stop/report BLOCKED if signing fails.
- SemVer 0.x discipline: start every new project at 0.1.0 with an explicit "early development / not production-ready" warning in README and 0.x releases; NEVER promote to stable 1.0 until the human Product Owner explicitly approves production readiness.
- GitHub metadata & world-class UX: set a crisp, product-focused one-line GitHub description (zero low-level implementation trivia) plus relevant topics, and maintain clean, scannable CLI/README standards.
- Fluent Persian docs: when Persian documentation is authored, write natural, idiomatic technical Persian (never stiff literal translation).
