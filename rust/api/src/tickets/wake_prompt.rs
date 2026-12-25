//! What a bot is told when it gets a ticket. Mirrors `ticketWakePrompt` in
//! `packages/adapters/src/runs/wakeups/wakes.prompt.ts`.

pub fn wake(ticket: &str) -> String {
    format!(
        "Work on ticket {ticket}. Read it with ticket_get. Keep progress in ticket comments and update its status with ticket_update. Use ask or approval cards when user input is needed."
    )
}
