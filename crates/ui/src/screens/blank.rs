use crate::{Route, Ui, kit::*, state::Screen};

pub struct Blank(pub Route);
impl Screen for Blank {
    fn title(&self, _: &Ui) -> String {
        self.0.section().to_owned()
    }
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        Sheet::new(self.0.section(), col()).build()
    }
}
