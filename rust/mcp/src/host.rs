//! Who asks a tool server, and what they do for it when it asks something back.

use rakazo_core::logging::{Context, Logger};
use rmcp::ClientHandler;
use rmcp::model::{
    ClientCapabilities, ClientConfig, CustomRequest, CustomResult, ElicitRequestParams,
    ElicitResult, ElicitationAction, ElicitationCapability, ErrorCode, ErrorData,
    FormElicitationCapability, Implementation, ProtocolVersion, RequestMetaObject,
};
use rmcp::service::{RequestContext, RoleClient};

/// The newest version of the protocol to begin a session with.
const NEWEST: ProtocolVersion = ProtocolVersion::V_2025_11_25;

#[derive(Clone)]
pub struct Host {
    config: ClientConfig,
    asks: bool,
    log: Logger,
    context: Context,
}

fn unknown() -> ErrorData {
    ErrorData::new(ErrorCode::METHOD_NOT_FOUND, "Method not found", None)
}

impl Host {
    /// `asks` says that the server may ask the person something.
    pub fn new(name: &str, asks: bool, log: Logger) -> Self {
        let mut can = ClientCapabilities::default();
        let form = FormElicitationCapability::new();
        can.elicitation = asks.then(|| ElicitationCapability::new().with_form(form));
        let info = Implementation::new(name, "0.1.0");
        Self {
            config: ClientConfig::new(can, info).with_protocol_version(NEWEST),
            asks,
            log,
            context: Context::here(),
        }
    }

    /// What a request says of itself that is part of no session.
    pub fn about(&self, version: ProtocolVersion) -> RequestMetaObject {
        let config = &self.config;
        RequestMetaObject::with_client_context(
            version,
            config.client_info.clone(),
            config.capabilities.clone(),
        )
    }

    /// What a request for tools says of itself where the server keeps a session.
    pub fn about_asking(&self) -> Option<RequestMetaObject> {
        self.asks.then(|| {
            let mut about = RequestMetaObject::new();
            about.set_client_capabilities(self.config.capabilities.clone());
            about
        })
    }
}

impl ClientHandler for Host {
    fn get_info(&self) -> ClientConfig {
        self.config.clone()
    }

    #[expect(deprecated, reason = "servers of older versions still ask")]
    async fn list_roots(
        &self,
        _: RequestContext<RoleClient>,
    ) -> Result<rmcp::model::ListRootsResult, ErrorData> {
        Err(unknown())
    }

    async fn on_custom_request(
        &self,
        _: CustomRequest,
        _: RequestContext<RoleClient>,
    ) -> Result<CustomResult, ErrorData> {
        Err(unknown())
    }

    async fn create_elicitation(
        &self,
        asked: ElicitRequestParams,
        _: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        if !self.asks {
            return Err(unknown());
        }
        if !matches!(asked, ElicitRequestParams::FormElicitationParams { .. }) {
            let message = "MCP error -32602: Client does not support URL-mode elicitation requests";
            return Err(ErrorData::invalid_params(message, None));
        }
        let fields = [("reason", "nobody_to_ask".into()), ("owner", "".into())];
        let log = async { self.log.info("mcp.elicitation.declined", &fields) };
        self.context.run(log).await;
        Ok(ElicitResult::new(ElicitationAction::Decline))
    }
}
