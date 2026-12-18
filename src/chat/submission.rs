//! A submitted message and the images staged with it.

use std::path::PathBuf;

/// An image saved to a private file until the message that shows it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedImage {
    pub(crate) id: usize,
    pub(crate) path: PathBuf,
    pub(crate) media_type: String,
}

impl StagedImage {
    pub(crate) fn marker(&self) -> String {
        format!("[Image #{}]", self.id)
    }
}

/// An image's location in editor characters, not an occurrence of its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttachedImage {
    pub(crate) start: usize,
    pub(crate) image: StagedImage,
}

impl AttachedImage {
    pub(crate) fn end(&self) -> usize {
        self.start + self.image.marker().chars().count()
    }
}

/// One editor submission with any staged clipboard images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Submission {
    pub(crate) text: String,
    pub(crate) images: Vec<AttachedImage>,
}

impl Submission {
    pub(crate) fn new(text: String, images: Vec<AttachedImage>) -> Self {
        Self { text, images }
    }

    pub(crate) fn has_images(&self) -> bool {
        !self.referenced_images().is_empty()
    }

    pub(crate) fn max_image_id(&self) -> usize {
        self.referenced_images()
            .iter()
            .map(|image| image.id)
            .max()
            .unwrap_or(0)
    }

    pub(crate) fn turn_input(&self, text: String) -> Result<crate::provider::TurnInput, String> {
        let mut images = Vec::new();
        for staged in self.referenced_images() {
            let bytes = std::fs::read(&staged.path)
                .map_err(|error| format!("cannot read {}: {error}", staged.path.display()))?;
            if bytes.len() > crate::image::MAX_IMAGE_BYTES {
                return Err(format!(
                    "{} exceeds the {}-byte image limit",
                    staged.path.display(),
                    crate::image::MAX_IMAGE_BYTES
                ));
            }
            let media_type = crate::image::media_type(&bytes).ok_or_else(|| {
                format!("{} is no longer a supported image", staged.path.display())
            })?;
            if media_type != staged.media_type {
                return Err(format!(
                    "{} changed after it was pasted",
                    staged.path.display()
                ));
            }
            images.push(crate::image::encode(media_type, &bytes));
        }
        Ok(crate::provider::TurnInput { text, images })
    }

    pub(crate) fn referenced_images(&self) -> Vec<&StagedImage> {
        let mut images = self
            .images
            .iter()
            .filter(|attached| {
                self.text
                    .chars()
                    .skip(attached.start)
                    .take(attached.end() - attached.start)
                    .eq(attached.image.marker().chars())
            })
            .collect::<Vec<_>>();
        images.sort_by_key(|attached| attached.start);
        images.into_iter().map(|attached| &attached.image).collect()
    }
}

impl From<String> for Submission {
    fn from(text: String) -> Self {
        Self::new(text, Vec::new())
    }
}

impl From<&str> for Submission {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}
