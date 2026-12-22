# TODO Backlog

## Sprint 1 - Urgent (Semaine du 23 septembre 2025)

### Infrastructure technique
- [x] **Réactiver OpenTelemetry** avec nouvelle API TracerProvider::builder()
- [x] ~~**Support Serde pour proto types**~~ - Sans objet : l'API REST a ses propres types JSON
- [x] **Connexion NATS réelle** - Implémenter EventBus avec vraie connexion
- [x] **Corriger les 10 warnings** de compilation (unused imports, dead code)
- [x] **Tests d'intégration** - Appels réels entre agents SIP, API, PostgreSQL, NATS (couverture non mesurée)

### Documentation
- [x] **Guide de démarrage rapide** - README avec quick start
- [x] **Documentation API REST** - OpenAPI/Swagger pour endpoints
- [x] **Architecture as-built** - Diagrammes de l'architecture réelle

### Services core
- [x] **Health checks complets** - /health avec status détaillé par composant
- [x] **Métriques Prometheus** - Exposer /metrics endpoint
- [x] **Graceful shutdown** - Gérer proprement SIGTERM/SIGINT

## Sprint 2 - SIP Core (Début octobre 2025)

### Signalisation SIP
- [x] **Parser SIP** - Bibliothèque `rvoip-sip` (ADR-001)
- [x] **REGISTER handler** - Gestion des enregistrements SIP
- [x] **OPTIONS handler** - Keep-alive et capability discovery (assuré par `rvoip-sip`)
- [x] **Session state machine** - FSM pour les appels
- [x] **Tests SIPp** - Scénarios automatisés

### Base de données
- [x] **Schema PostgreSQL** - Tables pour users, devices, calls
- [x] **Migrations SQLx** - Setup avec versioning
- [x] **Repository pattern** - Abstraction d'accès aux données

## Sprint 3 - Media & RTP (Mi-octobre 2025)

### Relais média
- [x] **RTP parser/builder** - Relais assuré par `rvoip-sip`
- [ ] **SRTP support** - Chiffrement des flux média
- [ ] **Codec negotiation** - G.711 fait (transcodage µ-law/A-law compris) ; reste G.729 et Opus
- [ ] **Jitter buffer** - Gestion de la QoS
- [ ] **DTMF detection** - RFC 2833

### Monitoring média
- [x] **Statistiques RTP** - Perte de paquets, jitter, latence
- [x] **MOS scoring** - Qualité perçue des appels
- [ ] **Recording API** - Interface pour enregistrement

## Téléphonie - Suite

- [ ] Trunks opérateurs et routage des appels sortants
- [ ] Transfert d'appel
- [ ] Files d'attente, messagerie vocale
- [ ] Enregistrements et appels partagés entre plusieurs instances (Redis)
- [ ] WebRTC
- [ ] Agent conversationnel : le nom du dépôt l'annonce, aucun document ne le décrit encore

## Backlog Technique (Non priorisé)

### Performance
- [ ] Benchmark avec `criterion` - Baseline de performance
- [ ] Profiling mémoire systématique - `miri`, `heaptrack`
- [ ] Load testing - 1000 appels simultanés objectif (premier essai court, sans RTP : 100 appels/s, 534 simultanés, 187 Mo)
- [ ] Connection pooling - Redis, PostgreSQL

### Sécurité
- [ ] TLS mutual authentication - mTLS entre services
- [x] **Limiter les essais de mot de passe SIP** - Par compte et par adresse source (`SIP_AUTH_MAX_FAILURES`)
- [x] **Authentifier les services entre eux** - Secret partagé sur l'interface gRPC (`INTERNAL_GRPC_TOKEN`)
- [ ] Rate limiting de l'API - Par IP et par user
- [ ] SIP sur TLS
- [ ] Audit logging - Journalisation sécurisée
- [ ] Secrets management - Vault ou similar

### DevOps
- [ ] Pipeline CI complet - Tests et linting faits ; reste le scan de sécurité
- [x] Dockerfile multi-stage - Images optimisées
- [ ] Helm charts - Déploiement Kubernetes
- [x] Monitoring stack - Grafana dashboards

### Intégrations
- [ ] Webhook system - Notifications d'événements
- [ ] REST API v2 - Version améliorée
- [ ] GraphQL endpoint - API alternative
- [ ] WebSocket support - Real-time updates

## Priorité Haute (ADR-001 legacy)
- [x] ~~Propager ADR-001 auprès de l'équipe~~ - Complété avec migration Rust
- [ ] Préparer PoC rvoip avec instrumentation mémoire
- [ ] Industrialiser pipeline de tests avec job mémoire
- [x] Esquisser config/environments/dev.env.template

## Priorité Moyenne
- [ ] Plan de formation équipe support et runbook incident
- [ ] Cartographier intégrations CRM/ERP disponibles
- [ ] Vérifier licences des dépendances crates

## Priorité Basse
- [ ] Options d'enregistrement appels chiffrés
- [ ] Stratégie multi-tenant (isolation données)
- [ ] Impact RGPD sur analytics et conservation

## Bugs connus

Limites connues de la version actuelle : voir la section « Limitations » du README.

## Notes

- Mettre à jour à chaque Sprint Planning/Review
- Versioning semantic : 0.x.y tant qu'en développement
- Objectif v1.0.0 : Q2 2026 avec SIP complet

---
*Dernière mise à jour : 2026-12-22 par Claude*