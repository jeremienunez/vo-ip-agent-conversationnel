# Tests

## Où ils sont

| Où | Quoi | Prérequis |
|----|------|-----------|
| `crates/*/src` | Tests unitaires, à côté du code | – |
| `crates/sip/tests/endpoint/` | La pile SIP : appels, authentification, transferts, réseau qui perd ou répète | – |
| `crates/media/tests/` | Le relais audio, sur de vrais ports | – |
| `crates/core/tests/` | Les règles, avec de faux téléphones et une horloge accélérée | – |
| `features/` | Ce que fait le service, en scénarios lisibles par tous, joués par `crates/signalling/tests/behaviour/` | – |
| `crates/signalling/tests/` | Le serveur complet : appels, transferts, chiffrement, enregistrements, interface de contrôle, programme | – |
| `crates/signalling/tests/attacks.rs` | Mots de passe devinés, enregistrements rejoués, inondations, étrangers qui s'en prennent à un appel | – |
| `crates/signalling/tests/concurrency.rs` | Tout le monde agit en même temps | – |
| `crates/signalling/tests/hostile_*.rs` | Des messages abîmés, lus par le code puis envoyés au serveur | – |
| `crates/signalling/tests/events.rs` | Les événements publiés | NATS |
| `crates/signalling/tests/sipp.rs` | Appels avec SIPp, une pile SIP indépendante, en UDP, TCP et TLS ; 1 000 appels à 100 par seconde | `sipp` |
| `crates/api/tests/rest/` | L'API devant un vrai serveur : accès, appels, administration, attaques, simultanéité, programme | PostgreSQL pour ceux qui créent des utilisateurs |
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

## Sécurité

Trois sortes de tests cherchent à nuire au service :

- **Des attaques connues**, une par test, dans les fichiers `attacks.rs` : deviner des mots de passe en parallèle, empêcher un abonné de se connecter, raccrocher l'appel de quelqu'un d'autre, occuper toutes les connexions, inonder le serveur.
- **Des messages abîmés**, dans `hostile_messages.rs` : des messages valides coupés, répétés, mélangés ou truffés de nombres énormes. Aucun ne doit arrêter le code qui les lit, ni l'occuper longtemps : dans le programme livré, une seule panique coupe tous les appels.
- **Les mêmes, envoyés au serveur** par des étrangers et par des abonnés malveillants, dans `hostile_network.rs`. Pendant ce temps, Alice et Bob doivent pouvoir s'appeler et s'entendre.

Une seconde de messages abîmés par test suffit à la CI. `make fuzz SECONDS=600` cherche plus longtemps, avec une graine nouvelle à chaque fois. Un échec affiche la sienne : `make fuzz SEED=…` renvoie les mêmes messages.

## Simultanéité

Les bogues les plus discrets naissent quand deux choses se croisent. `concurrency.rs` provoque ces croisements, avec un décalage qui change à chaque essai : les deux raccrochent, l'appelant renonce pendant que l'autre décroche, les deux se mettent en attente, le serveur s'arrête au milieu des appels. `a_restless_crowd_leaves_nothing_behind` fait agir huit téléphones au hasard, puis vérifie qu'il ne reste ni appel ni port occupé, et que l'appel suivant fonctionne.

Côté API, deux requêtes simultanées ne doivent jamais donner la même adresse à deux utilisateurs, ni laisser un téléphone sans propriétaire.

## Charge

`make load` mesure ce qu'un serveur supporte, dans son propre programme et optimisé, comme en production. Les téléphones tournent à côté, sur la même machine.

| `make load ONLY=…` | Question |
|--------------------|----------|
| `conversations` | Combien de conversations avant que le son en souffre ? |
| `calls` | Combien d'appels commencés et finis chaque seconde ? |
| `registrations` | Et si tous les téléphones revenaient en même temps ? |
| `attack` | Les abonnés sont-ils servis pendant une inondation ? |
| `endurance` | La mémoire cesse-t-elle de grandir ? |

`SECONDS=600` prolonge la mesure. Les résultats dépendent de la machine et de ce qu'elle fait d'autre ; ceux du [README](../../README.md#capacity) en sont un exemple.

## Intégration continue

| Fichier | Quand | Quoi |
|---------|-------|------|
| `ci.yml` | Chaque pull request, chaque changement de `main` | Format, Clippy, documentation ; tous les tests avec un seuil de couverture ; dépendances ; image Docker, démarrée et interrogée |
| `weekly.yml` | Chaque lundi, ou à la demande | Vulnérabilités connues des dépendances ; deux minutes de messages abîmés par test ; dix minutes d'endurance |
| `release.yml` | Chaque étiquette `v*.*.*` | Les vérifications de `ci.yml`, puis l'image et les notes de version |

Le seuil de couverture est `MIN_COVERAGE`, dans le `Makefile`.
