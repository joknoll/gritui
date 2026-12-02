// File tree adapted from GitUI. See LICENSE-GITUI in this directory.
mod error;
mod filetree;
mod filetreeitems;
mod item;

pub(crate) use self::{
    filetree::{FileTree, MoveSelection, VisualSelection},
    item::{FileTreeItem, TreeItemInfo},
};
