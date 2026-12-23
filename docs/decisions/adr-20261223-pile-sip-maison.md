# ADR-002 — Piles SIP et média écrites pour la plateforme

- **Date** : 23 décembre 2026
- **Statut** : Accepté
- **Remplace** : [ADR-001](adr-20250920-signalisation-stack.md)

## Contexte

La première version reposait sur la bibliothèque `rvoip-sip`. Elle tenait l'essentiel du téléphone : messages, transactions, dialogues, SDP, RTP. Le projet n'en maîtrisait donc ni le comportement, ni les défauts, ni le rythme.

- TLS, SRTP et les transferts manquaient.
- Elle amenait 541 paquets dans `Cargo.lock`, OpenSSL, `cmake` et un compilateur C++.
- Les règles du service (qui sonne, quand abandonner, qui a le droit de quoi) étaient mêlées à ses types, et ne se testaient qu'avec de vrais appels.

La demande est un serveur « entièrement fait maison », avec une architecture propre.

## Décision

1. **Écrire les deux piles** : `crates/sip` (RFC 3261, 3581 pour les routeurs, 3515 et 3891 pour les transferts) et `crates/media` (SDP, G.711, RTP et RTCP, SRTP avec clés SDES). Aucune bibliothèque de téléphonie.
2. **Isoler les règles** dans `crates/core` : ni réseau, ni base de données. Ce dont elles ont besoin est déclaré dans `ports` ; `crates/signalling/src/adapters` le fournit.
3. **Ne pas écrire la cryptographie de base.** AES, SHA, HMAC viennent des crates RustCrypto, TLS de `rustls`. Les protocoles construits dessus (Digest, SRTP, JWT) sont les nôtres. Une erreur dans une primitive ne se voit pas dans les tests ; ces crates sont relues et suivies.

`deny.toml` interdit le retour de `rvoip-sip`, d'OpenSSL et de `aws-lc`.

## Conséquences

- 371 paquets dans `Cargo.lock` au lieu de 541, un compilateur C suffit. (Cucumber, ajouté ensuite pour les tests seulement, a porté ce nombre à 434.)
- TLS, SRTP et les transferts existent, de bout en bout.
- Les règles se testent en quelques millisecondes, avec de faux téléphones et une horloge accélérée.
- **La conformité est à notre charge.** Chaque téléphone du marché a ses particularités, et la pile n'a été confrontée qu'à SIPp et à nos propres téléphones de test.
- Mesuré sur 1 000 appels simultanés sans audio : 82 Mo, pour un budget de 250 Mo. Débit essayé : 100 appels par seconde sans échec.

## Alternatives écartées

- **Garder `rvoip-sip`** et compléter ce qui manque : contraire à la demande, et dépendant d'un projet extérieur pour le cœur du produit.
- **Kamailio et RTPengine** : éprouvés, mais deux logiciels en C à configurer et à surveiller, et la logique des appels dans un troisième langage.

## Critères de révision

- Un téléphone visé qui ne peut pas être pris en charge à un coût raisonnable.
- Un trunk opérateur qui exige des mécanismes absents (SIP sur WebSocket, ICE, IMS…).
- Un besoin de haute disponibilité que la mémoire d'une seule instance ne permet pas.
