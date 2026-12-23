# Tests

## Où ils sont

| Où | Quoi | Prérequis |
|----|------|-----------|
| `crates/*/src` | Tests unitaires, à côté du code | – |
| `crates/sip/tests/endpoint/` | La pile SIP : appels, authentification, transferts, réseau qui perd ou répète | – |
| `crates/media/tests/` | Le relais audio, sur de vrais ports | – |
| `crates/core/tests/` | Les règles, avec de faux téléphones et une horloge accélérée | – |
| `features/` | Ce que fait le service, en scénarios lisibles par tous, joués par `crates/signalling/tests/behaviour/` | – |
| `crates/signalling/tests/` | Le serveur complet : appels, transferts, chiffrement, enregistrements, attaques, interface de contrôle, programme | – |
| `crates/signalling/tests/events.rs` | Les événements publiés | NATS |
| `crates/signalling/tests/sipp.rs` | Appels avec SIPp, une pile SIP indépendante, en UDP, TCP et TLS ; 1 000 appels à 100 par seconde | `sipp` |
| `crates/api/tests/rest/` | L'API devant un vrai serveur : accès, appels, administration, programme | PostgreSQL pour deux tests |
| `crates/common/tests/` | Stockage et bus d'événements | PostgreSQL, NATS |

`crates/testkit` fournit le serveur et les téléphones de ces tests. Ils utilisent les mêmes piles que le serveur : une erreur commise des deux côtés leur échapperait. C'est la raison d'être des tests SIPp.

Le son est vérifié pour de bon, de deux façons :

- **Des notes**, dans la plupart des tests : chaque téléphone émet la sienne, et le test cherche dans ce qu'il reçoit celle de l'autre.
- **De vraies voix**, dans `features/voice.feature` : une phrase en français et une en anglais, dites en même temps. Chacun doit recevoir la voix de l'autre en entier, sans qu'il manque 20 ms, et presque identique à l'enregistrement (plus de 30 dB). SIPp fait aussi l'écho d'une voix, pour qu'un programme extérieur soit à l'autre bout.

`make voice` passe un tel appel et garde ce que chacun a dit et entendu dans `target/voice`, à écouter avec n'importe quel lecteur. Les voix viennent de l'Open Speech Repository (`crates/testkit/voices/`).

## Les scénarios (BDD)

`features/` décrit le comportement attendu en anglais courant, au format Gherkin (`Given` / `When` / `Then`). Chaque scénario est joué sur un vrai serveur, avec de vrais appels entre téléphones simulés :

```gherkin
Scenario: The new person does not take the call
  When Bob transfers the call to Carol
  And Carol declines, being busy
  Then Bob is told that the transfer failed
  And Alice and Bob hear each other
```

| Fichier de `features/` | Sujet | Ce que font ses phrases |
|------------------------|-------|-------------------------|
| `registration.feature` | Enregistrer un téléphone, mots de passe | `steps/registration.rs` |
| `calls.feature` | Appeler, répondre, refuser, raccrocher | `steps/calls.rs` |
| `hold.feature` | Mettre en attente, reprendre | `steps/hold.rs` |
| `transfer.feature` | Transférer, avec ou sans annonce | `steps/transfer.rs` |
| `privacy.feature` | Chiffrement | `steps/privacy.rs` |
| `voice.feature` | De vraies voix, dans les deux sens | `steps/voice.rs` |

`make behaviour` les joue et affiche chaque phrase ; `make test` et la CI les jouent aussi. Une phrase que personne ne comprend est un échec.

Pour ajouter un comportement : écrire d'abord le scénario et le voir échouer, ajouter la phrase manquante dans `crates/signalling/tests/behaviour/steps/`, puis modifier le serveur. Un scénario parle de personnes et d'appels, jamais de SIP : les cas techniques restent dans les autres tests.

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
