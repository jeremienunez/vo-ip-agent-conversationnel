# Registre des Risques

| ID | Description | Impact | Probabilité | Propriétaire | Plan d'atténuation | Statut |
|----|-------------|--------|-------------|--------------|--------------------|--------|
| R1 | Maturité `rvoip` (couverture protocolaire/perf/mémoire) | Haut | Moyen | Tech Lead | Tests PoC précoces, benchmark SIPp, profilage mémoire, fallback Kamailio documenté | Clos : `rvoip` n'est plus utilisée (ADR-002). Remplacé par R6 |
| R2 | Performance RTP insuffisante | Haut | Moyen | DevOps | Tests charge Sprint 2, tuning kernel, scaling horizontal | Ouvert |
| R3 | Conformité RGPD (logs/enregistrements) | Moyen | Moyen | Responsable Sécurité | Anonymisation/pseudonymisation, politique rétention | Ouvert |
| R4 | Disponibilité infra (Kubernetes) | Haut | Faible | DevOps | Multi-zone, backup automatisé, monitoring | Ouvert |
| R5 | Régression mémoire non détectée en prod | Haut | Faible | QA | Pipelines `cargo miri`/`heaptrack`, alertes Prometheus mémoire, revues des rapports par sprint | Ouvert |
| R6 | Pile SIP écrite pour la plateforme, essayée seulement avec ses propres téléphones et SIPp | Haut | Moyen | Tech Lead | Essais avec les téléphones visés avant toute mise en service, test ajouté pour chaque défaut trouvé | Ouvert |
