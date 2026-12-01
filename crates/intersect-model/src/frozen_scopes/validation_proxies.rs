use super::IndexedScopeRead;
use crate::{
    core::frozen::{
        ClassId, DefaultItem, FeatureId, FeatureKind, FrozenError, LinkError, LinkValue, LinkView,
        Metamodel, ObjId,
    },
    rcore_fast::FastRead,
};
use std::collections::{BTreeMap, BTreeSet};

/// View-local handles for unresolved references, with the declared target
/// class and no stored payload. They are reached only through their slots.
pub(super) struct ValidationProxyRead<'v, 'model> {
    view: &'v LinkView<'model>,
    by_slot: BTreeMap<(ObjId, FeatureId, Option<usize>), ObjId>,
    by_identity: BTreeMap<String, ObjId>,
    proxies: Vec<ValidationProxy>,
    defaults: BTreeMap<(ObjId, FeatureId), DefaultItem>,
    proxy_defaults: BTreeSet<FeatureId>,
}
struct ValidationProxy {
    class: ClassId,
    identity: String,
}

impl<'v, 'model> ValidationProxyRead<'v, 'model> {
    pub(super) fn new(view: &'v LinkView<'model>) -> Result<Self, FrozenError> {
        let mut read = Self {
            view,
            by_slot: BTreeMap::new(),
            by_identity: BTreeMap::new(),
            proxies: Vec::new(),
            defaults: BTreeMap::new(),
            proxy_defaults: BTreeSet::new(),
        };
        for occurrence in view.unresolved_occurrences()? {
            let Some(class) = view
                .metamodel()
                .definition(occurrence.feature)
                .and_then(|feature| view.metamodel().class(&feature.target))
            else {
                continue;
            };
            // A builder can replace a proxy before linking. Only project
            // failures that still correspond to a live storage position.
            let Ok(index) = occurrence.index() else {
                continue;
            };
            let index_in_view = view
                .len()
                .checked_add(read.proxies.len())
                .ok_or(FrozenError::Capacity("validation proxy objects"))?;
            let id = ObjId::from_validation_index(index_in_view)?;
            let mut identity = format!("#unresolved/{index_in_view}");
            while view.lookup(&identity).is_some() {
                identity.push('/');
            }
            read.by_slot
                .insert((occurrence.owner, occurrence.feature, index), id);
            read.by_identity.insert(identity.clone(), id);
            read.proxies.push(ValidationProxy { class, identity });
        }
        Ok(read)
    }

    fn proxy(&self, obj: ObjId) -> Option<&ValidationProxy> {
        self.proxies.get(obj.index().checked_sub(self.view.len())?)
    }

    pub(super) fn install_defaults(&mut self, defaults: BTreeMap<(ObjId, FeatureId), DefaultItem>) {
        self.defaults = defaults;
    }

    pub(super) fn select_proxy_defaults(
        &mut self,
        features: &[FeatureId],
    ) -> Result<(), FrozenError> {
        let metamodel = self.view.metamodel();
        if features.iter().any(|feature| {
            metamodel
                .feature_info(*feature)
                .is_none_or(|info| info.kind != FeatureKind::Attribute || info.many || info.derived)
        }) {
            return Err(FrozenError::Scope(
                "Unresolved target defaults require selected stored scalar attributes".into(),
            ));
        }
        self.proxy_defaults.extend(features.iter().copied());
        Ok(())
    }

    fn inverse_containment(&self, obj: ObjId, feature: FeatureId) -> Option<ObjId> {
        let (parent, containment) = self.view.container(obj)?;
        let info = self.view.metamodel().feature_info(feature)?;
        if info.many || info.kind != FeatureKind::Reference || info.opposite != Some(containment) {
            return None;
        }
        let source_class = self.view.class(obj)?;
        let parent_class = self.view.class(parent)?;
        if self.view.default_slot(obj, source_class, feature) != Some(true)
            || !self.view.metamodel().conforms(parent_class, feature)
        {
            return None;
        }
        Some(parent)
    }
}

impl FastRead for ValidationProxyRead<'_, '_> {
    fn metamodel(&self) -> &Metamodel {
        self.view.metamodel()
    }
    fn is_unresolved(&self, obj: ObjId) -> bool {
        self.proxy(obj).is_some()
    }
    fn class(&self, obj: ObjId) -> Option<ClassId> {
        self.proxy(obj)
            .map(|proxy| proxy.class)
            .or_else(|| self.view.class(obj))
    }
    fn value(&self, obj: ObjId, feature: FeatureId) -> Result<Option<LinkValue<'_>>, LinkError> {
        if let Some(proxy) = self.proxy(obj) {
            let mm = self.view.metamodel();
            if self.proxy_defaults.contains(&feature) && mm.slot(proxy.class, feature).is_some() {
                return mm
                    .definition(feature)
                    .map(|definition| Some(LinkValue::Default(&definition.default)))
                    .ok_or(LinkError::Unresolved);
            }
            return Err(LinkError::Unresolved);
        }
        if let Some(target) = self
            .by_slot
            .get(&(obj, feature, None))
            .copied()
            .or_else(|| self.inverse_containment(obj, feature))
        {
            return Ok(Some(LinkValue::Ref(target)));
        }
        match self.defaults.get(&(obj, feature)) {
            Some(DefaultItem::Object(target)) => Ok(Some(LinkValue::Ref(*target))),
            Some(DefaultItem::Value(value)) => Ok(Some(LinkValue::Json(value))),
            None => self.view.value(obj, feature),
        }
    }

    fn item(
        &self,
        obj: ObjId,
        feature: FeatureId,
        index: usize,
    ) -> Result<Option<LinkValue<'_>>, LinkError> {
        if self.proxy(obj).is_some() {
            return Err(LinkError::Unresolved);
        }
        match self.by_slot.get(&(obj, feature, Some(index))) {
            Some(target) => Ok(Some(LinkValue::Ref(*target))),
            None => self.view.item(obj, feature, index),
        }
    }
    fn container(&self, obj: ObjId) -> Option<ObjId> {
        self.view.container(obj).map(|(parent, _)| parent)
    }
    fn children(&self, obj: ObjId) -> &[ObjId] {
        if self.proxy(obj).is_some() {
            return &[];
        }
        self.view.children(obj)
    }
    fn roots(&self) -> &[ObjId] {
        self.view.roots()
    }
    fn object_count(&self) -> usize {
        self.view.len()
    }
    fn identity(&self, obj: ObjId) -> Option<&str> {
        self.proxy(obj)
            .map(|proxy| proxy.identity.as_str())
            .or_else(|| self.view.identity(obj))
    }
    fn resource(&self, obj: ObjId) -> Option<&str> {
        self.view.resource(obj)
    }
}

impl IndexedScopeRead for ValidationProxyRead<'_, '_> {
    fn lookup(&self, identity: &str) -> Option<ObjId> {
        self.by_identity
            .get(identity)
            .copied()
            .or_else(|| self.view.lookup(identity))
    }
}
