# Modèle de Données

## 1. Schéma en place

Les migrations sont dans `crates/common/migrations/` et sont appliquées par les services au démarrage (`sqlx`). Ne jamais modifier une migration publiée : en ajouter une.

```mermaid
erDiagram
    USERS ||--o{ DEVICES : owns
```

- `users(id, email, display_name, role, status, created_at, updated_at)` : agents et administrateurs. L'adresse est unique sans tenir compte de la casse.
- `devices(id, user_id, auth_username, realm, auth_ha1, type, status, created_at, updated_at)` : terminaux SIP. L'adresse SIP est `sip:<auth_username>@<realm>`.
- `call_sessions(id, sip_call_id, node, caller, callee, direction, codec, started_at, answered_at, ended_at, outcome, sip_status, end_reason, packet_loss_percent, jitter_ms, mos)` : journal des appels. `caller` et `callee` sont des adresses SIP, pas des clés étrangères : le journal survit à la suppression des comptes.

`auth_ha1` est l'empreinte `MD5(utilisateur:realm:motdepasse)` imposée par l'authentification SIP Digest. Le mot de passe n'est pas conservé, mais cette empreinte suffit pour s'authentifier sur le domaine : elle se protège comme un mot de passe.

`node` identifie l'instance de signalisation. À son redémarrage, elle ferme avec l'issue `interrupted` les appels qu'elle avait laissés ouverts.

## 2. Schéma prévu

- `trunks(id, provider, sip_uri, status, capacity, failover_order)` : connexions opérateurs.
- `call_routes(id, name, priority, strategy, trunk_id, schedule_id)` : règles de routage.
- `audit_events(id, user_id, action, entity, metadata, created_at)` : actions administratives.
- `call_sessions.recording_path` : enregistrement de l'appel.

## 3. Stockage Série Temporelle (prévu)
- **Call Metrics** (TimescaleDB) : `call_metrics(call_session_id, jitter_avg, packet_loss, mos, interval)`.
- **Usage Stats** : consommation par trunk pour facturation.

## 4. Cache & Données Éphémères
- Aujourd'hui, les enregistrements SIP et les appels en cours sont dans la mémoire du service de signalisation.
- Cible : Redis stocke les sessions en cours (`SESSION:<Call-ID>`), tokens d'accès, throttle.
- TTL configurable (par défaut 15 min après fin de session).

## 5. Conformité Données (à faire)
- Chiffrement au repos : colonnes sensibles (`auth_ha1`, `recording_path`).
- Retention : call_sessions 12 mois, audit_events 24 mois, enregistrements 6 mois (ajustable).
- Anonymisation : données exportées pour analytics passent par pipeline de pseudonymisation.

Documenter toute évolution du schéma via migration `sqlx` et ADR.
