# Déploiement & Topologies

> **État** : seul l'environnement de développement existe. Les environnements de staging et de production, les pipelines de déploiement et les manifestes Kubernetes décrits ici sont la cible.

## 1. Environnements
- **Dev** : Docker Compose (`docker-compose.yml`), services Rust `voip-signalling` et `voip-api`, PostgreSQL, NATS ; observabilité, Consul, Redis et Kong par profils.
- **Staging** : Kubernetes (namespace dédié), autoscaling activé, trafic simulé (SIPp) pour tests de charge, monitoring complet.
- **Production** : Kubernetes multi-zone, ingress haute disponibilité, passerelles SBC en frontal, services Rust containerisés, BDD gérée (PostgreSQL HA), stockage S3 compatible.

## 2. Topologie Réseau (production)
- **Zone DMZ** : SBC/Load Balancer (Envoy) -> SIP Gateway Rust (`rvoip`) -> Media Relay (RTPengine).
- **Zone Applicative** : Services API/Core, brokers, jobs.
- **Zone Data** : PostgreSQL HA, Redis cluster, MinIO/S3, Elastic cluster.
- **Observabilité** : Prometheus + Grafana + Loki + Tempo, exporters dédiés (`rvoip` metrics, RTPengine exporter).

Les communications sensibles sont chiffrées (TLS/SRTP). Gestion des certificats via cert-manager/ACME interne.

## 3. Pipelines CI/CD
1. `build` : `cargo fmt` + `cargo clippy` + tests → `cargo miri` (sanity mémoire) → build container multi-arch (Rust) → profilage `heaptrack`/`memray` sur scénarios critiques → scan (Trivy/cargo-audit) → push registry.
2. `deploy` : génération manifests (Helm/Kustomize) → déploiement Terraform/Helm vers staging → tests e2e (SIPp) + stress mémoire (long-run) → promotion manuelle vers production.
3. `ops` : runbook automatisé (scripts/ops), plan de rollback (Helm release previous), vérif post-déploiement (alertes mémoire, budgets RSS).

## 4. Configuration & Secrets
- ConfigMap/Helm values pour paramètres non sensibles.
- Secrets : Vault ou Sealed Secrets (Kubernetes), rotation automatique.
- Modèles de variables par environnement dans `config/environments/<env>.env.template`.

Les services lisent uniquement des variables d'environnement. Une variable vide compte comme absente, et une valeur invalide arrête le service avec un message qui la nomme.

### Variables communes

| Variable | Défaut | Description |
|----------|--------|-------------|
| `SERVICE_NAME` | nom du service | Nom dans les journaux, les événements et les traces |
| `ENVIRONMENT` | `development` | Nom de l'environnement |
| `LOG_LEVEL` | `info` | Filtre des journaux (syntaxe `RUST_LOG`). Un simple niveau limite la bibliothèque SIP à `warn` ; `info,rvoip=info` affiche chaque paquet |
| `DATABASE_URL` | – | PostgreSQL. Le schéma est créé et migré au démarrage |
| `OTLP_ENDPOINT` | – | Collecteur de traces OTLP/gRPC, ex. `http://tempo:4317` |

### Signalisation (`voip-signalling`)

| Variable | Défaut | Description |
|----------|--------|-------------|
| `SIP_BIND_ADDR` | `127.0.0.1:5060` | Adresse d'écoute SIP (UDP et TCP) |
| `SIP_ADVERTISED_IP` | IP de `SIP_BIND_ADDR` | Adresse joignable par les téléphones, obligatoire si l'écoute est sur `0.0.0.0` |
| `SIP_DOMAIN` | IP annoncée | Domaine des abonnés et *realm* Digest. Le changer invalide les mots de passe des terminaux déjà créés |
| `SIP_DOMAIN_ALIASES` | – | Autres noms du serveur, séparés par des virgules |
| `SIP_ACCOUNTS` | – | Comptes de test `utilisateur:motdepasse,…` (développement) |
| `RTP_PORT_MIN`, `RTP_PORT_MAX` | `16384`, `32767` | Ports UDP du média |
| `SIP_RING_TIMEOUT_SECS` | `30` | Durée de sonnerie avant abandon |
| `SIP_MAX_CALL_SECS` | `14400` | Durée maximale d'un appel |
| `SIP_MEDIA_IDLE_TIMEOUT_SECS` | `60` | Coupe un appel sans RTP ; `0` désactive |
| `SIP_MAX_EXPIRES_SECS` | `3600` | Durée maximale d'un enregistrement |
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
| `SIGNALLING_GRPC_URL` | `http://127.0.0.1:50051` | Interface de contrôle de la signalisation |
| `INTERNAL_GRPC_TOKEN` | – | Le même secret que celui de la signalisation |
| `SIP_DOMAIN` | `127.0.0.1` | Doit être le même que celui de la signalisation |

## 5. Supervision & Alerting
- Tableaux de bord Grafana : signalisation Rust, médias, API, infrastructure, mémoire.
- Alertmanager : SLA appels, erreurs 5xx, latence, disponibilité base, jitter RTP, budgets mémoire.
- Logs structurés vers Loki, règles d'alerte sur taux d'échec.

## 6. Continuité d'Activité
- Backups PostgreSQL/MinIO quotidiens + tests de restauration mensuels.
- Clusters multi-zone, bascule automatique via kube-proxy/lb.
- Plan de désastre : redéploiement dans zone secondaire (Terraform + Ansible).

## 7. Conformité & Sécurité
- Politique réseau : NetworkPolicies, PodSecurityStandards (baseline).
- Traçabilité : audit log stocké 12 mois, accès restreint (IAM, RBAC).
- Pentest annuel, scans vulnérabilités en continu.

Mettez à jour ce document après chaque modification d'infrastructure ou pipeline.
