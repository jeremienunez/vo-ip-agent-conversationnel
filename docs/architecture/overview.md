# Vue d'ensemble

## 1. Les services

- **`voip-signalling`** : le central téléphonique. Les téléphones s'y enregistrent, ses appels y passent, son et signalisation. Un seul processus.
- **`voip-api`** : l'API REST. Elle ne possède aucun appel : elle pilote `voip-signalling` en gRPC, et lit PostgreSQL.

PostgreSQL (comptes, journal des appels), NATS (événements), Consul (annuaire de services) et le collecteur de traces sont facultatifs.

## 2. Le découpage du code

```mermaid
graph TD
    API[crates/api<br/>API REST] --> COMMON
    API -. gRPC .-> SIG
    SIG[crates/signalling<br/>serveur SIP] --> CORE[crates/core<br/>règles du téléphone]
    SIG --> SIP[crates/sip<br/>pile SIP]
    SIG --> MEDIA[crates/media<br/>pile média]
    SIG --> COMMON[crates/common<br/>réglages, stockage, événements]
```

Une flèche signifie « dépend de ». `core`, `sip` et `media` ne dépendent d'aucun autre crate du projet, et s'ignorent mutuellement. `crates/testkit`, absent du schéma, ne sert qu'aux tests.

### Les règles : `crates/core`

| Dossier | Contenu |
|---------|---------|
| `domain/` | Les mots du métier : adresse, téléphone, appel, qualité |
| `ports/` | Ce dont les règles ont besoin, sous forme de traits : `AccountStore`, `PhoneLines`, `MediaGateway`, `Observer` |
| `usecases/` | Ce que le service fait : enregistrer un téléphone (`phone_book`), freiner les essais de mot de passe (`limit_attempts`), mener un appel (`calls/`) |

`usecases/calls/` suit la vie d'un appel : `ringing` (qui sonne, qui répond), `conversation` (attente, reprise, touches, fin), `transfer`, `reports` (ce qu'on dit au téléphone qui a demandé le transfert), `party` (un interlocuteur), `registry` (les appels en cours), `service` (l'ensemble).

### Le monde réel : `crates/signalling/src/adapters`

| Module | Port de `core` | Relie à |
|--------|----------------|---------|
| `sip/` | `PhoneLines` | Les téléphones, avec `crates/sip` |
| `media` | `MediaGateway` | Le son, avec `crates/media` |
| `accounts` | `AccountStore` | La configuration et PostgreSQL |
| `observers/` | `Observer` | Prometheus, NATS, PostgreSQL |
| `grpc/` | – | L'API REST |
| `http_admin` | – | `/health` et `/metrics` |

`service.rs` assemble le tout, démarre et arrête dans l'ordre.

### Les protocoles : `crates/sip` et `crates/media`

`crates/sip` a un dossier par couche de la RFC 3261, de la plus basse à la plus haute : `message`, `auth`, `transport` (UDP, TCP, TLS), `transaction` (retransmissions, délais), `dialog`, `endpoint` (ce que voit l'application).

`crates/media` : `sdp` (descriptions), `negotiation` (accord sur les codecs et le chiffrement), `codec` (G.711), `rtp`, `srtp`, `relay` (ports UDP et transmission).

### L'API : `crates/api`

`routes/` a un fichier par ressource, `views/` décrit le JSON renvoyé, `auth/` les jetons et les droits, `signalling` parle à l'autre service.

### Le reste

- **`crates/common`** : ce dont les deux services ont besoin. `storage/` (PostgreSQL), `event_bus` (NATS), `telemetry/` (journaux, traces, métriques), `proto` (contrats gRPC), `config` et `env` (réglages).
- **`crates/testkit`** : un serveur complet et des téléphones simulés, qui sonnent, parlent et vérifient ce qu'ils entendent, y compris de vraies voix enregistrées.
- **`features/`** : le comportement attendu, en scénarios. Voir [Tests](../development/tests.md#les-scénarios-bdd).

## 3. Un appel

Chaque appel est fait de deux dialogues SIP indépendants, un par téléphone. Le serveur est l'interlocuteur de chacun, et relaie le son :

```mermaid
sequenceDiagram
    participant A as alice
    participant S as voip-signalling
    participant B as bob

    A->>S: INVITE
    S-->>A: 401 + défi Digest
    A->>S: INVITE + réponse Digest
    S->>B: INVITE
    B-->>S: 180 Ringing
    S-->>A: 180 Ringing
    B-->>S: 200 OK
    S-->>A: 200 OK
    A->>S: RTP
    S->>B: RTP
    B->>S: RTP
    S->>A: RTP
    A->>S: BYE
    S->>B: BYE
```

Le transfert remplace un des deux dialogues pendant que l'autre continue : la personne qui reste ne perd pas la communication. Les deux premiers gardent la leur jusqu'à ce que la nouvelle personne réponde ; si elle ne répond pas, rien n'a changé.

## 4. Les protections

| Risque | Réponse | Où |
|--------|---------|----|
| Deviner un mot de passe | Attente après trop d'échecs, par compte et par adresse. Un étranger ne bloque pas l'abonné : le compte n'attend que pour l'adresse d'où viennent les échecs | `core/usecases/limit_attempts` |
| Rejouer un enregistrement capturé | Un compteur par défi Digest | `sip/auth/server` |
| Se faire passer pour un autre abonné | L'identité prouvée doit être celle annoncée | `adapters/sip/identity` |
| Écouter ou injecter du son | Seules les adresses liées à l'appel sont acceptées ; SRTP avec protection contre le rejeu | `media/relay/gate`, `media/srtp` |
| Prendre l'appel de quelqu'un d'autre | Un transfert ne vise que ses propres appels | `core/usecases/calls/transfer` |
| Inonder le serveur de messages | Deux cents messages par seconde et par adresse, tant qu'aucun téléphone n'y a prouvé son identité | `sip/transport/pace` |
| Occuper toutes les places | Connexions, tailles de message et files bornées, en tout et par adresse | `sip/transport`, `sip/transaction` |
| Arrêter le service avec un message abîmé | Rien de ce qui est reçu n'est tenu pour valide ; rien n'en est recopié sans contrôle | `sip/message`, `media/sdp` |
| Épuiser l'API avec des requêtes inachevées | Durée et taille des requêtes bornées | `api/server`, `api/routes` |

## 5. Ce qui n'existe pas

Trunks opérateurs, routage, files d'attente, enregistrement, messagerie vocale, messages texte, WebRTC, plusieurs instances. Voir [`TODO.md`](../../TODO.md).
