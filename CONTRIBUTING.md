# Contributing

Thanks for your interest in Forgeshelf. Issues and pull requests are welcome.

## Before you start

For anything bigger than a small fix, open an issue first so the approach can be agreed on. Security problems go through the [security policy](SECURITY.md), not public issues.

## Development environment

Tools are pinned with [devbox](https://www.jetify.com/devbox) and driven by [Task](https://taskfile.dev):

```bash
devbox shell     # installs the git hooks (prek)
task install     # bun install, build
task dev         # backend and frontend with live reload
```

Use the tasks rather than calling `cargo` or `bun` directly; `task` lists them all.

## Pull requests

- Run `task lint` and `task test` before pushing. CI runs them too, with the PostgreSQL tests (`task test:rust:pg`) and the Playwright suite (`task test:e2e`); the podman suites run nightly (`.github/workflows/integration.yml`).
- One logical change per commit, with a [Conventional Commits](https://www.conventionalcommits.org/) message in English (`feat(fdroid): …`, `fix(cache): …`). The changelog and the next version are computed from them: only `feat`, `fix`, `perf` and breaking changes lead to a release, so use `chore`, `ci`, `docs`, `test` or `refactor` for anything that does not change the shipped software.
- A backend feature comes with its screen, and with unit (Vitest) and end-to-end (Playwright) tests when it touches the interface.
- Update the documentation (`README.md`, `docs/`) when behaviour or configuration changes.
- A recipe for the catalog goes in `recipes/<owner>/<repo>.yaml`: see [Recipe catalog](docs/reference.md#recipe-catalog), and run `task test:catalog`.

## License

By contributing, you agree that your contributions are licensed under the [Mozilla Public License 2.0](LICENSE).
