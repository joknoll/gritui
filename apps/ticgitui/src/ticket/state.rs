use uuid::Uuid;

pub(crate) enum Screen {
    Detail(Uuid),
    New { title: String },
    Comment { id: Uuid, body: String },
    Archive(Uuid),
}

pub(crate) enum CreateMode {
    Create,
    CreateAndEdit,
}
