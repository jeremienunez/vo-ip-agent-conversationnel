# Observabilité

## 1. Journaux
- Les services écrivent des journaux JSON sur la sortie standard. `LOG_LEVEL` règle le filtre.
- Les mots de passe, jetons et URL avec identifiants n'y figurent pas.
- À faire : journal des actions administratives, envoi vers Loki (aucun collecteur n'est configuré).

## 2. Métriques Prometheus

Signalisation, sur `ADMIN_BIND_ADDR` :

| Métrique | Type | Description |
|----------|------|-------------|
| `voip_calls_active_total` | jauge | Appels en cours |
| `voip_calls_total{outcome}` | compteur | Appels terminés : `completed`, `busy`, `no_answer`, `cancelled`, `rejected`, `failed` |
| `voip_call_setup_duration_seconds` | histogramme | De la demande d'appel à la réponse, sonnerie comprise |
| `voip_call_duration_seconds` | histogramme | Durée de conversation |
| `voip_registration_total{result}` | compteur | Demandes d'enregistrement par résultat |
| `voip_registrations_active` | jauge | Téléphones enregistrés |
| `voip_media_sessions_active` | jauge | Relais RTP ouverts |
| `voip_rtp_packet_loss_ratio` | histogramme | Pertes par appel et par sens (0 à 1) |
| `voip_rtp_jitter_seconds` | histogramme | Gigue par appel et par sens |
| `voip_call_journal_errors_total` | compteur | Appels non écrits dans le journal |

API REST, sur `/metrics` : `voip_api_requests_total{method,route,status}` et `voip_api_request_duration_seconds{method,route}`.

Les deux services exposent aussi `voip_process_resident_memory_bytes`, le temps processeur et les descripteurs ouverts.

## 3. Événements

Publiés sur NATS quand `NATS_URL` est défini, encodés en Protocol Buffers (`Event` de `crates/common/proto/common.proto`) :

- `voip.call.started` (à la demande, puis quand le téléphone sonne), `answered`, `held`, `resumed`, `transferred`, `ended`, `failed` ;
- `voip.registration.success`, `voip.registration.expired`.

Les détails sont dans `metadata`. `correlation_id` est l'identifiant de l'appel ou de l'enregistrement.

## 4. Traces
- Export OTLP/gRPC vers Tempo quand `OTLP_ENDPOINT` est défini.
- À faire : propagation W3C (`traceparent`) entre l'API et la signalisation.

## 5. Alertes
Les règles sont dans `config/prometheus/alerts.yml` : `HighCallSetupFailureRate`, `HighRTPPacketLoss`, `RegistrationDrop`, `APIErrorRate`, `CallJournalErrors`, `MemoryBudgetExceeded` et `ServiceDown`. Aucun Alertmanager n'est configuré.

## 6. Tableau de bord

« VoIP overview », dans `config/grafana/dashboards/` : appels en cours et par résultat, délai de réponse, pertes et gigue, enregistrements, requêtes de l'API, mémoire.
