# Forgeshelf — Plan de conception

> Proxy cache centralisé, multi-forges, piloté par les releases : surveillance des releases, gestion de dépôts de packages et mise en cache à la demande.

## 1. Principes de conception

| Principe | Pourquoi |
|---|---|
| Lecture des en-têtes de package par **HTTP Range** (64 Ko pour un `.deb`, 256 Ko pour un `.rpm`) | Permet de générer les métadonnées **sans télécharger le binaire**. C'est la base du lazy caching. |
| **Store d'en-têtes parsés**, indexé par le SHA256 de l'asset et versionné (`deb/v1/{sha}`) | Chaque asset n'est parsé qu'une fois, et on peut invalider en changeant de version de parser. |
| Filtre sur le **digest SHA256 GitHub** (exposé depuis juin 2025) | Fournit des checksums fiables sans avoir téléchargé le fichier. |
| **Blobs de métadonnées adressés par contenu** (`by-hash`, `{sha}-primary.xml.gz`) | Un client qui lit un `repomd.xml` ou un `InRelease` ancien n'a jamais d'incohérence. |
| **Snapshot complet ou rien** (503 + `Retry-After` si un en-tête manque) | On ne publie jamais un index partiel. |
| Hash des IDs de release + digests pour **invalider le cache** | Permet de détecter un changement côté forge à moindre coût. |
| **Canaux** `stable` et `prerelease` | Le client choisit d'inclure ou non les prereleases. |
| Signature des métadonnées seulement (`repo_gpgcheck=1`, `gpgcheck=0`) | Les packages ne sont pas re-signés, donc ils n'ont pas besoin d'être téléchargés. |
| **Snapshots immuables + environnements** (`preprod`, `prod`) qui pointent vers un snapshot | La promotion et le rollback sont atomiques. |
| Rafraîchissement du `Date:` du Release lors d'un rollback | Sinon apt refuse un Release plus ancien. |
| Bascule atomique, avec `InRelease` remplacé en dernier | Les clients ne voient jamais d'état cassé. |
| **File de tâches** + logs par étapes visibles en direct dans l'interface | Donne de la visibilité sur la synchronisation. |
| Statistiques d'accès comptées dans l'application | Pas besoin de parser les logs d'un reverse proxy. |
| Génération des métadonnées en Rust natif, **sans appels shell** (pas d'apt-ftparchive, de createrepo_c ni de gpg) | Ni injection de commande, ni dépendance système. Le code est testable unitairement. |
| `repomd.xml` **signé**, clé par instance avec option par shelf | Cohérence de sécurité entre apt et rpm. |

## 2. Concepts métier

```
Forge (GitHub, plus tard GitLab, Forgejo/Codeberg)
  └─ Source       = un dépôt surveillé (owner/repo) + règles de sélection
       └─ Release → Asset (fichier .deb/.rpm/.apk + digest)
                      └─ PackageMeta (en-tête parsé, indexé par sha256)

Shelf (étagère)  = un dépôt publié, d'un format donné (apt | rpm | fdroid)
  ├─ agrège N Sources (ou une seule)
  ├─ Channel : stable | prerelease
  ├─ Snapshot : état figé et signé des métadonnées
  └─ Environment (optionnel) : prod → snapshot X
```

- **Source** : on déclare `owner/repo`, puis on coche les formats voulus (`deb`, `rpm`, `apk`). On peut ajouter des filtres : regex d'inclusion ou d'exclusion sur le nom des assets, architectures, garder les N dernières releases, inclure ou non les prereleases.
- **Shelf** : c'est ce que voient les clients.
  - **MVP : une shelf agrégée unique par format.** Elle regroupe toutes les sources qui ont coché ce format.
    - `/apt` → `deb https://forgeshelf/apt stable main`
    - `/rpm` → `baseurl=https://forgeshelf/rpm`
    - `/fdroid/repo` → URL à ajouter dans F-Droid
  - **Ensuite : plusieurs shelves par format** (`/s/{shelf}/apt`, …). On choisit les sources de chaque shelf, et on peut ajouter une shelf automatique par source.
  - Le modèle de données prévoit plusieurs shelves dès le départ. Au MVP, seule la shelf `default` est créée par format, et l'interface ne permet pas d'en ajouter d'autres.
- **Visibilité** : chaque shelf est `public` (accès anonyme) ou `private` (authentification obligatoire).
  - Les clients s'authentifient en HTTP Basic, avec un **token de lecture** comme mot de passe :
    - apt : `/etc/apt/auth.conf.d/forgeshelf.conf`
    - dnf : `username=` et `password=` dans le `.repo`
    - F-Droid : identifiants du dépôt
  - Une source n'apparaît que dans les shelves qui la contiennent. On ne génère pas d'index différent selon l'utilisateur.
  - Au MVP, la visibilité se règle donc par format. Un format est entièrement public ou entièrement privé.
- **Lazy cache** :
  - Les métadonnées sont générées à partir des en-têtes, récupérés par Range.
  - Un binaire n'est téléchargé qu'à la **première requête client**. Il est alors streamé vers le client et écrit en cache en même temps, puis vérifié contre le digest.
  - Les requêtes suivantes sont servies depuis le cache.
  - Une politique d'éviction (taille max ou ancienneté) vide le cache.

## 3. Architecture technique

> L'architecture reprend celle de **GearTrack**, sans la partie Tauri, mais **toutes les dépendances sont à leur dernière version** plutôt qu'alignées sur GearTrack : workspace Cargo en couches (core / persistence / http), Actix-web, sea-orm, JWT + argon2, casbin, monorepo bun avec Vue 3 + Vuetify, devbox, Taskfile, prek, deux images Docker derrière Caddy.

```
┌─ web (Caddy) ───────────────────────────────────────────────┐
│  /            front Vue 3 + Vuetify (statique, SPA)         │
│  /api/*       ─┐                                            │
│  /apt/* /rpm/* /fdroid/* /s/* ─┴─► reverse_proxy http:8080  │
└─────────────────────────────────────────────────────────────┘
┌─ http (binaire Rust shelf-http) ────────────────────────────┐
│ Actix-web                                                   │
│  ├─ /api/v1/*   API REST (JWT, contrôle casbin)             │
│  ├─ /apt /rpm /fdroid  shelves (anonyme ou HTTP Basic)      │
│  └─ /health                                                 │
│ Workers tokio : poller · indexer · publisher · janitor      │
│ Stockage : SQLite ou PostgreSQL (sea-orm)                   │
│            blobs + cache binaires via OpenDAL (FS | S3)     │
└─────────────────────────────────────────────────────────────┘
```

### Stack backend (Rust 1.99, edition 2024, licence MPL-2.0)

| Besoin | Choix | Origine |
|---|---|---|
| HTTP | `actix-web` 4.22 + `actix-cors` 0.7 | GearTrack |
| Base de données | `sea-orm` 2.0 + `sea-orm-migration` (sqlx 0.9), features `sqlx-sqlite` et `sqlx-postgres`. `connect()` choisit le backend selon `DATABASE_URL`, `map_db_err()` traduit les erreurs (unicité, conflit). | GearTrack (`gear-persistence/src/db.rs`) |
| Auth UI / API | `argon2` 0.6 pour les mots de passe, `jsonwebtoken` 12 pour le JWT (`JWT_SECRET`, `JWT_TTL_HOURS`), extracteur Actix `AuthUser` | GearTrack (`gear-http/src/auth.rs`) |
| Permissions | `casbin` 2.20 (`runtime-tokio`, `incremental`), avec `MemoryAdapter` rechargé depuis la base. Détails plus bas. | GearTrack (`gear-http/src/rbac.rs`) |
| Auth clients apt/dnf/F-Droid | HTTP Basic, avec un token de lecture hashé en SHA256 | nouveau |
| Logs | `log` + `env_logger`, plus un middleware request-id | GearTrack |
| Erreurs | `thiserror` 2 dans les crates lib, `anyhow` dans le binaire | GearTrack |
| IDs | `uuid` v7 | GearTrack |
| Client forge | `reqwest` 0.13 (rustls avec aws-lc-rs, pour l'échange de clés post-quantique ; Range, ETag) | nouveau |
| Stockage | `opendal` 0.60 (FS, S3) | nouveau |
| Parsing `.deb` | `ar` + `tar` + `flate2` / `liblzma` / `zstd` | nouveau |
| Parsing `.rpm` | `rpm` (rpm-rs), ou un parser d'en-tête maison | nouveau |
| Parsing `.apk` | `zip` (central directory par Range) + `axmldecoder` + parsing de l'APK Signing Block | nouveau |
| XML | `quick-xml` | nouveau |
| Signature OpenPGP | `pgp` (rPGP) | nouveau |
| Signature F-Droid | `cms` + `rsa` + `x509-cert` (RustCrypto) | nouveau |
| Planification | `tokio` (intervalles), `tokio-cron-scheduler` si besoin | nouveau |

### Permissions (casbin)

On garde le schéma de GearTrack : modèle `sub, obj, act` avec un matcher d'égalité stricte. Les niveaux implicites sont **pré-expansés au chargement** des policies, donc `enforce()` se réduit à une recherche dans un index. Les policies sont reconstruites depuis la table `grants` au démarrage et après chaque modification, avec un verrou de rechargement.

| Élément | Valeurs |
|---|---|
| Sujets | `user:<uuid>` (session UI/API), `token:<uuid>` (token de lecture), `anonymous` |
| Objets | `instance`, `shelf:<uuid>`, `source:<uuid>` |
| Actions (niveaux) | `read` < `maintain` < `admin`. `admin` implique `maintain` et `read`. |

Règles :
- **Shelf `public`** : la policy `anonymous, shelf:<id>, read` est **dérivée de `shelves.visibility`** à chaque chargement des policies, et n'est jamais stockée dans `grants`. Les deux ne peuvent donc pas diverger. Passer la shelf en `private`, puis recharger, retire la policy. La visibilité est ainsi gérée par casbin, sans cas particulier dans le code.
- **Token de lecture** : il reçoit `read` sur une ou plusieurs shelves (au MVP, sur toutes les shelves `default`).
- **Instance admin** (`users.role = admin`) : contourne casbin, comme `OrgAuthority::InstanceAdmin` dans GearTrack.
- **Maintainer** : peut gérer les sources et déclencher une synchronisation ou une republication, mais pas les utilisateurs ni les clés.
- Un refus renvoie toujours **403**, que l'objet existe ou non (`require_access`). Pour les endpoints de dépôt anonymes : 401 avec `WWW-Authenticate: Basic`, pour que apt et dnf envoient leurs identifiants.

### Stack frontend (monorepo bun)

Reprise de `packages/gear-web` sans `@tauri-apps/api` ni `zxing-wasm` :
- Vue 3.5, **Vuetify 4** (`vite-plugin-vuetify`), `@mdi/font`, `@fontsource-variable/inter`
- Pinia 4 avec `pinia-plugin-persistedstate`, vue-router 5
- vue-i18n (FR/EN)
- `qrcode`, utile pour afficher l'URL du dépôt F-Droid
- Vite 8, TypeScript 6.0 (vue-tsc 3 ne supporte pas encore TypeScript 7 natif), Vitest 5 + `happy-dom` 21 + `@vue/test-utils`
- Playwright figé sur la version de Chromium packagée dans nix (1.64.1)
- **`@forgeshelf/client`** : client TypeScript écrit à la main sur le modèle de `gear-client`, sans l'implémentation Tauri (seulement `http.ts`, `auth.ts`, `errors.ts`, `types.ts`)
- **`@forgeshelf/e2e`** : tests Playwright sur le backend et le front

### Organisation du code

```
forgeshelf/
├─ Cargo.toml                 workspace + [workspace.dependencies]
├─ crates/
│  ├─ shelf-core/             modèles, traits Repository, services métier (sans I/O)
│  ├─ shelf-persistence/      entités sea-orm, migrations mNNNN_*.rs, SeaOrmRepository
│  ├─ shelf-forge/            trait Forge + impl GitHub (Forgejo/GitLab ensuite)
│  ├─ shelf-formats/          parsers deb/rpm/apk + générateurs apt/rpm/fdroid
│  ├─ shelf-signing/          OpenPGP + signature JAR
│  ├─ shelf-storage/          OpenDAL, cache LRU, single-flight
│  ├─ shelf-sync/             poller des sources et synchronisation des releases
│  └─ shelf-http/             main Actix, handlers, auth.rs, rbac.rs, casbin/model.conf,
│                             workers ; tests/ d'intégration (SQLite en mémoire)
├─ packages/
│  ├─ forgeshelf-web/
│  ├─ forgeshelf-client/
│  └─ forgeshelf-e2e/
├─ docker/  http.Dockerfile · web.Dockerfile · Caddyfile
├─ docker-compose.yml         db (postgres:19) + http + web
├─ devbox.json · Taskfile.yml · prek.toml · .taplo.toml · .cargo/audit.toml
├─ package.json (workspaces bun) · .env.example · .envrc
└─ README.md · README.fr.md
```

### Traits d'extension

```rust
#[async_trait]
trait Forge {
    async fn list_releases(&self, repo: &RepoRef, etag: Option<&str>) -> Result<Changed<Vec<Release>>>;
    async fn asset_url(&self, asset: &Asset) -> Result<Url>;
    fn auth_headers(&self) -> HeaderMap;
}

trait PackageFormat {            // deb, rpm, apk
    fn matches(&self, asset: &Asset) -> bool;
    async fn read_meta(&self, src: &dyn RangeReader) -> Result<PackageMeta>;
}

trait RepoPublisher {            // apt, rpm, fdroid
    async fn build(&self, pkgs: &[PackageEntry], signer: &Signer) -> Result<Snapshot>;
    fn route(&self, path: &str, snap: &Snapshot) -> Resolved; // blob | binaire | 404
}
```

## 4. Points d'attention

1. **APK Android et dépôt F-Droid** : il faut parser l'AndroidManifest binaire (package, versionCode, minSdk), récupérer le certificat du signataire et l'icône. Il faut aussi signer l'index au format JAR (PKCS#7). C'est le format le plus coûteux : on le traite en dernier.
2. **Un APK qui n'est pas signé** par le développeur ne s'installe pas. On exclut ces fichiers et on le signale dans l'interface.
3. **Rate limit GitHub** : 5000 requêtes/h avec un token. On utilise les requêtes conditionnelles (`If-None-Match`, les réponses 304 ne sont pas décomptées) et un intervalle de polling adaptatif. Les webhooks sont prévus en option.
4. **Ordre des versions** : il faut comparer les versions Debian (epoch:upstream-revision), rpmvercmp et le versionCode Android. On s'appuie sur les crates existantes ou sur des tests de référence.
5. **Intégrité du cache** : un binaire n'est publié dans le cache qu'après vérification du SHA256. Le streaming vers le client se fait en parallèle. Si le hash est faux, on supprime le fichier et on renvoie une erreur sur la requête suivante.
6. **Pas de re-signature des packages par défaut** (`gpgcheck=0`, `repo_gpgcheck=1`). La re-signature RPM pourra être une option, mais elle impose de télécharger le binaire et va donc contre le lazy caching.

## 5. Liste des tâches

Estimations pour une personne seule, à temps partiel raisonnable. j = jour de travail.

### Phase 0 — Socle repris de GearTrack (≈ 3 j)
- [x] 0.1 Créer le workspace Cargo (`shelf-core`, `shelf-persistence`, `shelf-http` et les crates vides des autres couches), en reprenant le `[workspace.dependencies]` de GearTrack sans Tauri
- [x] 0.2 Créer le monorepo bun : `forgeshelf-web` (copie allégée de `gear-web`), `forgeshelf-client` (sur le modèle de `gear-client`, HTTP seulement), `forgeshelf-e2e` (Playwright)
- [x] 0.3 Ajouter `devbox.json` (copie de GearTrack, sans les libs GTK/webkit/gstreamer ni `cargo-tauri`), `Taskfile.yml` (mêmes noms de tâches : `lint`, `fmt`, `test`, `test:e2e`, `dev`, `audit`, `precommit:*`, sans `tauri:*`), `prek.toml`, `.taplo.toml` et `.cargo/audit.toml` (le `CLAUDE.md` reste hors du dépôt, dans le répertoire parent)
- [x] 0.4 Mettre en place la CI sur GitHub Actions (le runner Forgejo était trop limité) : `task lint` et `task test`, avec les tests Rust sur SQLite et sur PostgreSQL, et `task audit` chaque semaine
- [x] 0.5 Créer `shelf-http` : Actix, `/health`, config par variables d'env (`DATABASE_URL`, `JWT_SECRET`, `BIND_ADDR`…), request-id, CORS
- [x] 0.6 Écrire les entités sea-orm et les migrations : `users`, `grants`, `read_tokens`, `forges`, `sources`, `releases`, `assets`, `package_meta`, `shelves`, `shelf_sources`, `snapshots`, `cache_entries`, `tasks`
- [x] 0.7 Ajouter l'authentification (login, JWT, argon2, admin initial) et casbin (`model.conf`, `Rbac::bootstrap/reload`, `require_access`, policy `anonymous`)
- [x] 0.8 Ajouter `docker/` (http et web avec Caddy, qui proxifie aussi `/apt/*`, `/rpm/*`, `/fdroid/*` et `/s/*`, avec le slash final pour que `/s` ne capture pas d'autres chemins) et `docker-compose.yml` (postgres:19)

### Phase 1 — Surveillance GitHub (≈ 4 j)
- [x] 1.1 Définir le trait `Forge` et l'implémenter pour GitHub (releases paginées, token, ETag)
- [x] 1.2 Écrire le CRUD des Sources (API) avec les règles de sélection : formats, regex, architectures, N dernières releases, prerelease
- [x] 1.3 Écrire le worker de polling (intervalle par source, backoff, compteur de rate limit)
- [x] 1.4 Synchroniser `releases` et `assets` en base, en excluant les drafts et les assets sans digest
- [x] 1.5 Émettre un événement « nouvelle release » (base des notifications, voir phase 7)

### Phase 2 — Parsing des en-têtes (≈ 5 j)
- [x] 2.1 Écrire un `RangeReader` (HTTP Range qui suit les redirections GitHub, avec une échelle de tailles)
- [x] 2.2 Écrire le parser `.deb` : ar → `control.tar.{gz,xz,zst}` → champs control
- [x] 2.3 Écrire le parser `.rpm` : lead, signature, header, tags nécessaires à primary/filelists/other
- [x] 2.4 Mettre en place le store `package_meta` indexé `{format}/v{n}/{sha256}`, avec un indexer à concurrence limitée
- [x] 2.5 Écrire les tests sur des fixtures réelles (`.deb` en gz/xz/zst, `.rpm` avec en-têtes UTF-8 et volumineux)

### Phase 3 — Publication APT et RPM (≈ 6 j)
- [x] 3.1 Gérer les clés OpenPGP : générer ou importer une clé par instance, exposer `public.key` (la clé par shelf, prévue dans le schéma, arrive avec la 8.0e)
- [x] 3.2 Écrire le générateur APT : `Packages(.gz)`, `Release`, `InRelease`, `Release.gpg`, avec `by-hash`
- [x] 3.3 Écrire le générateur RPM : primary, filelists et other en `.xml.gz`, `repomd.xml` et `repomd.xml.asc` (noms préfixés par le hash)
- [x] 3.4 Créer le modèle Shelf, prévu pour plusieurs shelves. Au MVP, créer automatiquement une shelf `default` par format, qui agrège toutes les sources ayant coché ce format, avec les canaux stable et prerelease.
- [x] 3.5 Écrire le publisher : snapshot immuable, blobs adressés par contenu, bascule atomique vers le snapshot courant. Un nouveau snapshot est créé à chaque changement de source.
- [x] 3.6 Router `/apt/...` et `/rpm/...` vers la shelf `default` (le routeur est prêt pour `/s/{shelf}/…`)
- [x] 3.6b Définir la visibilité d'une shelf (`public` ou `private`, qui ajoute ou retire la policy casbin `anonymous`). Écrire un extracteur Actix HTTP Basic qui transforme un token de lecture en sujet `token:<id>`, et permettre de créer et révoquer ces tokens.
- [x] 3.7 Tester de bout en bout dans des conteneurs `debian:13` et `fedora` (`apt update && apt install`, `dnf install`), en anonyme puis avec authentification

### Phase 4 — Lazy cache des binaires (≈ 4 j)
- [x] 4.1 Créer l'abstraction de stockage OpenDAL (FS local, S3)
- [x] 4.2 Sur cache miss : récupérer depuis la forge, streamer vers le client et écrire en cache en même temps, vérifier le SHA256, puis valider l'entrée
- [x] 4.3 Dédupliquer les téléchargements concurrents d'un même asset (single-flight)
- [x] 4.4 Supporter les requêtes `Range` et `HEAD` côté client, avec `ETag` et `Last-Modified`
- [x] 4.5 Écrire le janitor : éviction LRU par taille max ou âge, purge des snapshots non référencés
- [x] 4.6 Gérer les dépôts privés : proxy authentifié, sans jamais rediriger vers une URL portant un token

### Phase 5 — Interface Vue 3 + Vuetify (≈ 6 j)

> **Développement par tranches verticales** : le front d'une fonctionnalité est livré avec son API (dans la même tâche ou juste après), au lieu d'attendre cette phase. Les écrans dont l'API existe déjà (connexion, sources, releases, activité) sont faits en premier. Les autres suivent leur fonctionnalité backend : Dépôts après la phase 3, Tokens après 3.6b, état d'indexation après la phase 2.

- [x] 5.0 Écrire le tableau de bord : nombre de sources, sources en erreur, nouvelles releases des 7 derniers jours, fil d'activité et état de l'API
- [x] 5.1 Créer le layout, la page de login et le store d'auth Pinia, et compléter `@forgeshelf/client` au fil de l'API
- [x] 5.1b Écrire la page Utilisateurs et permissions (admin, maintainer), branchée sur les grants casbin
- [x] 5.2 Écrire la page Sources : liste (formats, dernière vérification, état), ajout depuis `owner/repo` ou une URL GitHub, choix des formats et filtres, édition, suppression avec confirmation, « Vérifier maintenant »
- [x] 5.2b Ajouter l'autocomplétion GitHub et l'aperçu des assets détectés par format, avec la route backend correspondante (recherche de dépôts, liste des assets de la dernière release)
- [x] 5.3 Écrire le détail d'une Source : règles, dernière vérification et erreur, releases et paquets (taille, SHA-256, téléchargement), édition et « Vérifier maintenant ». L'état d'indexation des en-têtes y est affiché depuis la 2.4.
- [x] 5.4 Écrire la page Dépôts (une carte par format) : visibilité, sources incluses, et **snippets d'installation** prêts à copier, en version anonyme ou avec token (`.sources` + `auth.conf.d`, `.repo`, URL F-Droid avec QR code) — F-Droid (URL et QR code) reporté en 6.7, le dépôt F-Droid n'étant pas encore servi
- [x] 5.4b Écrire la page Tokens de lecture : création, révocation, date de dernière utilisation
- [x] 5.5 Écrire la page Tâches avec les logs en direct (SSE)
- [x] 5.6 Écrire la page Cache et Stats : taille, taux de hit, téléchargements par package

### Phase 6 — Android / F-Droid (≈ 6 j)
- [x] 6.1 Écrire le parser APK par Range : EOCD → central directory → `AndroidManifest.xml` → APK Signing Block (certificat signataire)
- [x] 6.2 Extraire l'icône (lazy, mise en cache)
- [x] 6.3 Écrire le générateur d'index F-Droid v2 (`index-v2.json`, `entry.json`) et v1 pour la compatibilité
- [x] 6.4 Signer l'index au format JAR (keystore de l'instance, empreinte affichée dans l'interface)
- [x] 6.5 Router `/fdroid/repo/...` vers la shelf `default` du format F-Droid
- [x] 6.6 Tester avec un vrai client F-Droid, en anonyme puis avec authentification : fdroidcl (index, fiche, téléchargement de l'APK vérifié) et vérification JAR de la JVM contre l'empreinte publiée, en podman (`task test:clients`)
- [ ] 6.6b Tester le client F-Droid officiel ou Droid-ify sur un émulateur Android (ajout du dépôt par URL avec empreinte, installation), en anonyme puis avec authentification
- [x] 6.7 Afficher sur la page Dépôts l'URL F-Droid avec son QR code, en anonyme ou avec token

### Phase 7 — Exploitation (≈ 4 j)
- [x] 7.1 Publier les images Docker `forgeshelf-http` et `forgeshelf-web` dans le registry, avec un `docker-compose` d'exemple en SQLite et un en PostgreSQL
- [x] 7.2 Envoyer les notifications de nouvelle release : webhook, ntfy, email
- [x] 7.3 Exposer les métriques Prometheus et un endpoint de readiness
- [x] 7.4 Ajouter les environnements (`prod` → snapshot X) avec promotion et rollback, en rafraîchissant `Date:`
- [x] 7.5 Écrire la documentation : README, guide d'installation, exemples client

### Phase 8 — Plusieurs shelves par format (≈ 4 j)
- [x] 8.0a Écrire l'API et l'interface de CRUD des shelves (nom, format, sources choisies, visibilité)
- [x] 8.0b Ajouter les routes `/s/{shelf}/{apt|rpm|fdroid}`, en gardant `/apt`, `/rpm` et `/fdroid` comme alias de `default` — en place depuis les phases 3 et 6 ; vérifié pour les trois formats, les canaux, les clés publiques et les environnements
- [x] 8.0c Ajouter la shelf automatique par source (`/gh/{owner}/{repo}/…`), désactivable
- [x] 8.0d Permettre de restreindre un token de lecture à certaines shelves
- [x] 8.0e Permettre en option une clé de signature par shelf

### Phase 8b — Authentification externe (≈ 2 j d'exploration, puis ≈ 8 j : OIDC 4 j, GitHub 2 j, LDAP 2 j)
- [x] 8b.1 Explorer la connexion via LDAP, OIDC et OAuth2 : bibliothèques Rust disponibles, correspondance des groupes et claims avec les rôles et les grants casbin, création des comptes à la première connexion, cohabitation avec les comptes locaux, impact sur les tokens de lecture ; conclure par une recommandation et un découpage en tâches — voir [`external-auth.md`](external-auth.md) : OIDC d'abord, puis GitHub, LDAP direct à la demande
- [x] 8b.2 Préparer le schéma : `users.provider` et `external_id`, mot de passe facultatif, `grants.origin` ; refuser la connexion locale aux comptes sans mot de passe
- [x] 8b.3 Implémenter la connexion OIDC (découverte, code + PKCE + nonce, contrôle de l'ID token, session habituelle), la création au premier login avec groupe requis facultatif, et les tests (fournisseur simulé, Dex en podman : `task test:oidc`)
- [x] 8b.4 Écrire les règles groupe → rôle et grants (API et page Utilisateurs), appliquées à chaque connexion avec l'origine des grants, et le rôle épinglé à la main
- [x] 8b.5 Adapter la page de connexion et les comptes : bouton du fournisseur, `FORGESHELF_LOCAL_LOGIN`, fournisseur affiché, liaison d'un compte local à une identité externe
- [x] 8b.6 Gérer les départs : durée de session des comptes externes, expiration obligatoire de leurs tokens de lecture
- [x] 8b.7 Ajouter la connexion GitHub (application OAuth, règles par organisation et équipe)
- [x] 8b.8 Ajouter LDAP en direct, à la demande (bind et recherche, groupes, contrôle quotidien, tests contre lldap : `task test:ldap`)

### Phase 9 — Multi-forges (≈ 3 j par forge)
- [x] 9.1 Implémenter Forgejo/Gitea (Codeberg)
- [x] 9.2 Implémenter GitLab (releases + generic packages ; vérifier la disponibilité des digests)
- [x] 9.3a Ajouter le format Alpine (`.apk` nommés `<nom>-<version>-r<N>.apk`) : lecture du flux de contrôle par Range, `APKINDEX.tar.gz` signé RSA par architecture, dépôt `/alpine/<canal>`, écran et test avec un vrai `apk`
- [x] 9.3b Ajouter le format Arch (`.pkg.tar.zst`) : `.PKGINFO` par Range, base `forgeshelf.db` signée OpenPGP, dépôt `/arch/<canal>/<arch>`, écran et test avec un vrai `pacman`
- [x] 9.3c Ajouter les AppImage : liste (`index.json`) et adresse stable de la dernière version par application et architecture (`latest/<nom>-<arch>.AppImage`)

**Total MVP (phases 0 à 5 : APT + RPM, une shelf par format, accès anonyme et authentifié, UI)** : environ 31 jours de travail. Le socle copié de GearTrack fait gagner du temps sur l'auth, la persistance et l'outillage, mais il faut ajouter casbin et la page Utilisateurs.
**Avec F-Droid (phase 6) et l'exploitation (phase 7)** : environ 41 jours.
**Avec plusieurs shelves par format (phase 8)** : environ 45 jours.

## 6. Décisions

| Sujet | Décision |
|---|---|
| `.apk` | Dépôt **F-Droid** (Android), pas Alpine |
| Shelves | MVP : **une shelf agrégée par format** (`/apt`, `/rpm`, `/fdroid`). Plusieurs shelves par format en phase 8. Le modèle de données est prévu pour plusieurs shelves dès le départ. |
| Base de données | **SQLite et PostgreSQL**, via sea-orm, avec des migrations communes et une CI qui teste les deux |
| Stack | Architecture de GearTrack sans Tauri, dépendances à leur dernière version : Actix-web, sea-orm, JWT + argon2, casbin, monorepo bun Vue 3 + Vuetify, devbox, Taskfile, prek, Caddy |
| Licence | MPL-2.0 (comme GearTrack) |
| Workflow Git | Une branche et un worktree dédiés par tâche |
| Accès clients | **Anonyme et authentifié** : visibilité `public` ou `private` par shelf, HTTP Basic avec des tokens de lecture |
