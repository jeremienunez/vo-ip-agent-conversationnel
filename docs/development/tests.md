# Stratégie de Tests

| Où | Quoi | Prérequis |
|----|------|-----------|
| `crates/*/src` | Tests unitaires, à côté du code | – |
| `crates/signalling/tests/calls.rs` | Appels entre de vrais agents SIP, avec audio dans les deux sens | – |
| `crates/signalling/tests/replay.rs` | Un enregistrement capturé ne peut pas être rejoué | – |
| `crates/signalling/tests/sipp.rs` | Interopérabilité avec SIPp, une pile SIP indépendante | `sipp` (paquet `sip-tester`) |
| `crates/api/tests/rest.rs` | API REST devant un vrai service de signalisation | PostgreSQL pour le dernier test |
| `crates/testkit` | Service de signalisation et téléphones partagés par ces tests | – |
| `crates/common/tests/` | Stockage et bus d'événements | PostgreSQL, NATS |

`make test` lance ceux qui n'ont pas de prérequis. `make test-integration` les lance tous :

```bash
docker compose up -d postgres nats
docker compose exec -e PGPASSWORD=voip_secret postgres createdb -U voip voip_test
export TEST_DATABASE_URL=postgresql://voip:voip_secret@127.0.0.1:5432/voip_test
export TEST_NATS_URL=nats://voip:nats_secret@127.0.0.1:4222
make test-integration
```

Les tests n'utilisent que l'interface de bouclage et des ports libres. Ils ajoutent des lignes aux noms uniques et ne suppriment rien d'autre : utiliser malgré tout une base dédiée.

À faire : tests de charge répétables, mesure de la couverture.
