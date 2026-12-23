# Tests

## Où ils sont

| Où | Quoi | Prérequis |
|----|------|-----------|
| `crates/*/src` | Tests unitaires, à côté du code | – |
| `crates/sip/tests/` | La pile SIP : appels, authentification, transferts, réseau qui perd ou répète | – |
| `crates/media/tests/` | Le relais audio, sur de vrais ports | – |
| `crates/core/tests/` | Les règles, avec de faux téléphones et une horloge accélérée | – |
| `crates/signalling/tests/` | Le serveur complet : appels, transferts, chiffrement, enregistrements, attaques, interface de contrôle, programme | – |
| `crates/signalling/tests/events.rs` | Les événements publiés | NATS |
| `crates/signalling/tests/sipp.rs` | Appels avec SIPp, une pile SIP indépendante, en UDP, TCP et TLS ; 1 000 appels à 100 par seconde | `sipp` |
| `crates/api/tests/` | L'API devant un vrai serveur : accès, appels, administration, programme | PostgreSQL pour deux tests |
| `crates/common/tests/` | Stockage et bus d'événements | PostgreSQL, NATS |

`crates/testkit` fournit le serveur et les téléphones de ces tests. Ils utilisent les mêmes piles que le serveur : une erreur commise des deux côtés leur échapperait. C'est la raison d'être des tests SIPp.

Le son est vérifié pour de bon : chaque téléphone émet une note différente, et le test cherche dans ce qu'il reçoit la note de l'autre.

## Les lancer

`make test` lance ceux qui n'ont pas de prérequis. `make test-integration` les lance tous, et `make coverage` mesure en plus la couverture :

```bash
docker compose up -d --wait postgres nats
docker compose exec -e PGPASSWORD=voip_secret postgres createdb -U voip voip_test
export TEST_DATABASE_URL=postgresql://voip:voip_secret@127.0.0.1:5432/voip_test
export TEST_NATS_URL=nats://voip:nats_secret@127.0.0.1:4222
make coverage
```

SIPp : paquet `sip-tester` sur Debian et Ubuntu, ou le programme publié sur [sa page GitHub](https://github.com/SIPp/sipp/releases). La CI utilise la version 3.8.1.

Les tests n'utilisent que l'interface de bouclage et des ports libres. Ils ajoutent des lignes aux noms uniques et ne suppriment rien d'autre : utiliser malgré tout une base dédiée.

## Charge

`make load CALLS=500 SECONDS=30` met 500 paires de téléphones en conversation et compte le son perdu.

## Intégration continue

| Fichier | Quand | Quoi |
|---------|-------|------|
| `ci.yml` | Chaque pull request, chaque changement de `main` | Format, Clippy, documentation ; tous les tests avec un seuil de couverture ; dépendances ; image Docker, démarrée et interrogée |
| `security.yml` | Chaque lundi | Vulnérabilités connues des dépendances |
| `release.yml` | Chaque étiquette `v*.*.*` | Les vérifications de `ci.yml`, puis l'image et les notes de version |

Le seuil de couverture est `MIN_COVERAGE`, dans le `Makefile`.
