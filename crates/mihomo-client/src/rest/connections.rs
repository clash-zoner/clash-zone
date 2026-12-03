use reqwest::Method;

use crate::{
    Connections, Result,
    client::{Client, Payload, Wait},
};

impl Client {
    pub async fn connections(&self) -> Result<Connections> {
        self.get(&["connections"], &[], Wait::Quick).await
    }

    pub async fn close_connection(&self, id: &str) -> Result<()> {
        self.act(
            Method::DELETE,
            &["connections", id],
            Payload::Empty,
            Wait::Quick,
        )
        .await
    }

    pub async fn close_all_connections(&self) -> Result<()> {
        self.act(
            Method::DELETE,
            &["connections"],
            Payload::Empty,
            Wait::Quick,
        )
        .await
    }
}
