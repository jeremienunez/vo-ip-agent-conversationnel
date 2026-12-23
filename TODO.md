# À faire

Ce qui existe est décrit dans le [README](README.md) et le [journal des versions](CHANGELOG.md). Le plan de 2025 est conservé dans [`docs/project/`](docs/project/README.md).

## Avant une mise en service

- [ ] Essayer les téléphones réellement visés (Linphone, Zoiper, postes Yealink, Grandstream…) et corriger ce qui en ressort
- [ ] Essayer derrière un vrai routeur et sur un réseau qui perd des paquets
- [ ] Laisser tourner plusieurs jours sous charge, et surveiller la mémoire (`make load ONLY=endurance SECONDS=…`)
- [ ] Mesurer la charge depuis une autre machine, à travers un vrai réseau
- [ ] Limiter les requêtes de l'API par client
- [ ] Limiter le nombre d'appels simultanés par abonné
- [ ] Journal des actions administratives
- [ ] Décider de la durée de conservation du journal des appels, et l'appliquer
- [ ] Envoyer les alertes quelque part (Alertmanager)

## Décisions attendues

Chacune change l'architecture : à trancher avant de coder.

- [ ] **L'agent conversationnel.** Le nom du dépôt l'annonce, aucun document ne le décrit. Quel rôle, quelle voix, quel fournisseur ?
- [ ] **Appeler l'extérieur.** Quel opérateur (trunk SIP) ? Avec quel plan de numérotation, et quels numéros d'urgence ?
- [ ] **Enregistrer les appels.** Avec quel consentement, quelle durée, quel stockage ?
- [ ] **Survivre à la perte d'une machine.** Plusieurs instances supposent de partager les enregistrements et les appels
- [ ] **Appeler depuis un navigateur** (WebRTC : ICE, DTLS-SRTP, Opus)

## Téléphonie

- [ ] Files d'attente et groupes d'appel
- [ ] Messagerie vocale (répondeur)
- [ ] Messages texte entre abonnés (SIP MESSAGE)
- [ ] Renvois (occupé, non-réponse, permanent) et « ne pas déranger »
- [ ] Conversion d'autres codecs (Opus, G.722, G.729)
- [ ] Présence et voyants de ligne (SUBSCRIBE/NOTIFY)

## Technique

- [ ] Tester la migration d'une base qui contient déjà des données, et une coupure de PostgreSQL en plein service
- [ ] Publier une première version : `release.yml` n'a encore jamais tourné
- [ ] Adapter le code à `tonic` 0.14 et à `ctr` 0.10, proposés par Dependabot
- [ ] Transmettre le contexte de trace (`traceparent`) de l'API à la signalisation
- [ ] Recharger le certificat TLS sans redémarrer
- [ ] Chiffrer le trafic entre les deux services (TLS mutuel)
- [ ] Image pour ARM
- [ ] Manifestes Kubernetes, si c'est la cible retenue
