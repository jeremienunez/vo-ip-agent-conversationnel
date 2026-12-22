# Architecture Blueprint

Ce dossier rassemble les artefacts d'architecture pour la plateforme VoIP. Il est structuré comme suit :

- `overview.md` : vision d'ensemble, composants, diagrammes de séquence.
- `deployment.md` : topologies d'infrastructure, exposition réseau, flux inter-composants.
- `data-model.md` : modèles de données et schémas de persistance.
- `../api/openapi.yaml` : description de l'API REST.
- `observability.md` : instrumentation, métriques clés, logs et traces.
- `adr-*.md` : décisions d'architecture majeures (créées au fil du projet).

Maintenir ces documents à jour à chaque décision structurante. Les diagrammes (PlantUML/Mermaid) doivent être versionnés dans `docs/architecture/diagrams/`.
