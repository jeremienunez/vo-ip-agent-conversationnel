# Développer

| Document | Contenu |
|----------|---------|
| Cette page | Le travail de tous les jours, les règles du code, les dépendances |
| [`tests.md`](tests.md) | Où sont les tests, comment les lancer, ce que fait la CI |
| [`releases.md`](releases.md) | Publier une version |

## Tous les jours

```bash
./scripts/bootstrap.sh   # une fois : la version de Rust et les outils
make help                # toutes les commandes
make lint test           # avant chaque commit, sans rien d'autre à installer
```

La CI refait ces vérifications, et y ajoute PostgreSQL, NATS, SIPp, l'audit des dépendances et l'image Docker.

## Où écrire

| Pour changer | Aller dans |
|--------------|------------|
| Ce que fait le service (qui sonne, qui a le droit de quoi) | `crates/core/src/usecases`, après avoir écrit le scénario dans `features/` |
| La façon de parler aux téléphones | `crates/sip`, ou `crates/media` pour le son |
| Une route de l'API | `crates/api/src/routes`, et `docs/api/openapi.yaml` |
| Une table | Une nouvelle migration dans `crates/common/migrations/`, et [`data-model.md`](../architecture/data-model.md) |
| Un réglage | `config.rs` du service, et [`deployment.md`](../architecture/deployment.md#4-variables) |
| Une métrique ou un événement | `crates/signalling/src/adapters/observers`, et [`observability.md`](../architecture/observability.md) |

[`overview.md`](../architecture/overview.md) explique ce découpage.

## Les règles du code

- **Aucune exception de lint** (`#[allow]`) : corriger la cause. Il reste un seul `#[expect]`, justifié sur place, dans `crates/sip/src/transport/tls.rs`.
- **Pas de panique** dans ce qui est livré : `unwrap`, `expect` et `panic!` sont refusés hors des tests, `unsafe` partout.
- **Rien du réseau n'est digne de confiance** : une longueur se vérifie, une file se borne, une erreur est un résultat ordinaire.
- **`core`, `sip` et `media` restent indépendants** les uns des autres, et des autres crates du projet.
- **Aucune bibliothèque de téléphonie** : `deny.toml` bloque le retour de `rvoip-sip` ([ADR-002](../decisions/adr-20261223-pile-sip-maison.md)).
- **Un défaut trouvé donne un test**, écrit avant la correction.
- Le `mod.rs` d'un dossier de plusieurs fichiers commence par leur liste. Le code et les messages de commit sont en anglais.

## Les dépendances

Dependabot propose les mises à jour chaque mois (`.github/dependabot.yml`). Certaines familles sont groupées, car elles ne compilent qu'ensemble : `opentelemetry`, et `tonic` avec `prost`. Une proposition dont la CI échoue demande un changement du code : ne pas la fusionner telle quelle.

La version de Rust se change à la main, partout à la fois : `rust-toolchain.toml`, `Dockerfile`, `rust-version` dans `Cargo.toml`, et le badge du `README.md`.
