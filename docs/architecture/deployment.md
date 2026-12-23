# Déploiement

Seul l'environnement de développement (`docker-compose.yml`) est fourni. Ce document dit ce qu'il faut savoir pour aller plus loin.

## 1. L'image

Une seule image pour les deux programmes ; la commande choisit lequel :

```bash
docker build -t voip-platform .
docker run voip-platform voip-signalling
docker run voip-platform voip-api
```

Elle tourne sous un compte sans privilège et ne contient, en plus des programmes, que les certificats racine et `curl` pour les sondes. Chaque version publiée est sur `ghcr.io/jeremienunez/vo-ip-agent-conversationnel` : voir [Publier une version](../development/releases.md).

## 2. Les ports

| Port | Service | À ouvrir à |
|------|---------|------------|
| 5060 UDP et TCP | SIP | Téléphones |
| 5061 TCP | SIP sur TLS, si activé | Téléphones |
| 16384–32767 UDP | Son (`RTP_PORT_MIN`–`RTP_PORT_MAX`) | Téléphones |
| 3000 TCP | API REST | Clients, derrière un proxy HTTPS |
| 50051 TCP | Interface de contrôle gRPC | L'API seulement |
| 8081 TCP | `/health` et `/metrics` de la signalisation | Supervision seulement |

Un appel occupe quatre ports UDP : deux par téléphone. Chacun compte comme un fichier ouvert : le service relève lui-même sa limite jusqu'au maximum permis (`ulimit -Hn`), et indique au démarrage combien d'appels elle autorise.

Dans Docker, chaque port publié coûte une règle de redirection : `docker-compose.yml` se limite à cent, soit 25 appels. Pour davantage, faire tourner `voip-signalling` sur le réseau de la machine (`network_mode: host`).

## 3. Avant une mise en service

- Essayer les téléphones réellement utilisés : la pile n'a été confrontée qu'à SIPp et à ses propres téléphones de test.
- Activer TLS avec un certificat reconnu par les téléphones, et `MEDIA_ENCRYPTION=required` s'ils savent tous chiffrer.
- Créer les comptes par l'API, et laisser `SIP_ACCOUNTS` vide.
- Placer l'API derrière un proxy HTTPS : elle parle HTTP en clair.
- Garder gRPC, NATS et PostgreSQL sur un réseau privé.
- Filtrer les ports SIP par adresse quand c'est possible : un port 5060 ouvert à Internet est attaqué dès les premières minutes. Le service limite chaque adresse inconnue à 200 messages par seconde ; contre une attaque venue de milliers d'adresses, il faut un pare-feu ou la protection de l'hébergeur.
- Sous Linux, autoriser un grand tampon de réception, pour absorber le retour simultané de milliers de téléphones : `sysctl -w net.core.rmem_max=4194304`. Le service le demande au démarrage et se contente de ce qu'il obtient.
- Compter environ 25 Ko de mémoire par appel, gardés 32 secondes après sa fin comme le demande SIP.
- Sauvegarder PostgreSQL.
- Prévoir la coupure : à l'arrêt (`SIGTERM`), les appels en cours sont raccrochés et inscrits au journal. Au redémarrage, chaque téléphone doit se réenregistrer avant d'être joignable.

Une seule instance de `voip-signalling` par domaine : les enregistrements et les appels sont dans sa mémoire. `voip-api` ne garde rien et peut être répliquée.

## 4. Variables

Les services lisent uniquement des variables d'environnement. Une variable vide compte comme absente, et une valeur invalide arrête le service avec un message qui la nomme.

### Variables communes

| Variable | Défaut | Description |
|----------|--------|-------------|
| `SERVICE_NAME` | nom du service | Nom dans les journaux, les événements et les traces |
| `ENVIRONMENT` | `dev` | Nom de l'environnement, transmis à Consul |
| `LOG_LEVEL` | `info` | Filtre des journaux (syntaxe `RUST_LOG`). `info,voip_sip=trace` détaille la pile SIP seule. `RUST_LOG`, s'il est défini, l'emporte |
| `DATABASE_URL` | – | PostgreSQL. Le schéma est créé et migré au démarrage |
| `OTLP_ENDPOINT` | – | Collecteur de traces OTLP/gRPC, ex. `http://tempo:4317` |

### Signalisation (`voip-signalling`)

| Variable | Défaut | Description |
|----------|--------|-------------|
| `SIP_BIND_ADDR` | `127.0.0.1:5060` | Adresse d'écoute SIP (UDP et TCP) |
| `SIP_TLS_BIND_ADDR` | – | Adresse d'écoute SIP sur TLS, port 5061 en général. Vide : pas de TLS |
| `SIP_TLS_CERT_PATH`, `SIP_TLS_KEY_PATH` | – | Certificat (chaîne complète) et clé, au format PEM. Obligatoires avec `SIP_TLS_BIND_ADDR`, lus au démarrage |
| `SIP_ADVERTISED_IP` | IP de `SIP_BIND_ADDR` | Adresse joignable par les téléphones, obligatoire si l'écoute est sur `0.0.0.0` |
| `SIP_DOMAIN` | IP annoncée | Domaine des abonnés et *realm* Digest. Le changer invalide les mots de passe des terminaux déjà créés |
| `SIP_DOMAIN_ALIASES` | – | Autres noms du serveur, séparés par des virgules |
| `SIP_ACCOUNTS` | – | Comptes de test `utilisateur:motdepasse,…` (développement) |
| `RTP_PORT_MIN`, `RTP_PORT_MAX` | `16384`, `32767` | Ports UDP du média, quatre au moins |
| `MEDIA_ENCRYPTION` | `auto` | Son chiffré (SRTP). `auto` : proposé aux téléphones connectés en TLS. `on_request` : seulement à ceux qui le demandent. `required` : un appel qui ne peut pas être chiffré est refusé |
| `SIP_RING_TIMEOUT_SECS` | `30` | Durée de sonnerie avant abandon |
| `SIP_MAX_CALL_SECS` | `14400` | Durée maximale d'un appel |
| `SIP_MEDIA_IDLE_TIMEOUT_SECS` | `60` | Coupe un appel sans RTP ; `0` désactive |
| `SIP_MAX_EXPIRES_SECS` | `3600` | Durée maximale d'un enregistrement, 60 au moins |
| `SIP_AUTH_MAX_FAILURES` | `10` | Mots de passe faux acceptés d'un même téléphone avant de le faire attendre, dix fois plus pour une adresse IP entière ; `0` désactive |
| `SIP_AUTH_BLOCK_SECS` | `300` | Durée de cette attente |
| `GRPC_BIND_ADDR` | `127.0.0.1:50051` | Interface de contrôle, à n'exposer qu'à l'API |
| `INTERNAL_GRPC_TOKEN` | – | Secret attendu sur cette interface, 32 caractères au moins. Obligatoire si `GRPC_BIND_ADDR` est joignable d'une autre machine. Il circule en clair : garder un réseau privé entre les services |
| `ADMIN_BIND_ADDR` | `127.0.0.1:8081` | `/health` et `/metrics` |
| `NATS_URL` | – | Bus d'événements, identifiants compris |
| `CONSUL_ADDR` | – | Enregistre le service dans Consul |

### API REST (`voip-api`)

| Variable | Défaut | Description |
|----------|--------|-------------|
| `JWT_SECRET` | obligatoire | Signe les jetons, 32 caractères au moins |
| `API_BIND_ADDR` | `127.0.0.1:3000` | Adresse d'écoute HTTP |
| `API_REQUEST_TIMEOUT_SECS` | `30` | Temps laissé à un client pour envoyer sa requête, et au service pour y répondre |
| `SIGNALLING_GRPC_URL` | `http://127.0.0.1:50051` | Interface de contrôle de la signalisation |
| `INTERNAL_GRPC_TOKEN` | – | Le même secret que celui de la signalisation |
| `SIP_DOMAIN` | `127.0.0.1` | Doit être le même que celui de la signalisation |
