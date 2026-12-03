# Glossary

| pgCodeKeeper term | Meaning | Tuskwright name |
|---|---|---|
| `PgDatabase` | The whole schema model of one database: schemas, objects, dependencies | `model::Database` |
| `AbstractStatement` | One database object (table, view, function, ...) with its DDL and its children | `model::Object` |
| `PgProjectLoader` | Reads a project folder into a `PgDatabase` | `project::load` |
| `PgModelExporter` | Writes a `PgDatabase` to the project layout | `project::export` |
| `PgDumpLoader` | Parses a SQL script/dump into a `PgDatabase` | `loader::from_sql` |
| `PgJdbcLoader` | Reads a live database's catalogs into a `PgDatabase` | `loader::from_db` |
| `TreeElement` / `DiffTree` | Tree of objects marked left-only, right-only or both-differ | `diff::Tree` |
| `DepcyGraph` / `DepcyResolver` | Dependency graph and the ordering of create, alter and drop actions | `graph::Graph`, `graph::resolve` |
| `ActionsToScriptConverter` | Turns ordered actions into DDL statements | `script::build` |
| `SQLScript` | The migration script being assembled | `script::Script` |
| `IgnoreList` | Rules hiding objects from compare/deploy (`.pgcodekeeperignore`) | `ignore::List` |
| `PgCodeKeeperApi` | Public entry: `createTree`, `diff`, `exportToProject`, `analyzeDependencies`, `checkDangerousStatements`, `runSQL` | `tuskwright::api` |
