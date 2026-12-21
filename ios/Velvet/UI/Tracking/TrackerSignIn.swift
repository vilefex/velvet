import UIKit

/// Signs the user in to a tracker on the service's own website, shown in Velvet's in-app web view
/// (`TrackerWebLoginViewController`). Each service uses the mechanism it offers:
/// * OAuth services (MyAnimeList, AniList, MangaBaka, Shikimori, Bangumi, Hikka): the service's authorization
///   page; the `velvet://auth/<service>` redirect is caught inside the web view and the core checks `state`,
///   runs PKCE and exchanges / refreshes the tokens.
/// * Kitsu and MangaUpdates offer no OAuth sign-in for apps: the user signs in on the real site, and the
///   API session the site creates is verified and taken over by the core (see `TrackerWebLoginViewController`).
///   Hikka and MangaBaka work the same way whenever the build has no OAuth application for them (Hikka: the
///   site's `auth` cookie; MangaBaka: a personal access token the site's session creates).
/// * AniList and MyAnimeList need an OAuth application. When the build has none, the user signs in on the
///   real site once and Velvet registers an application for that account (`TrackerWebLoginViewController.Flow
///   .provision`); the regular OAuth sign-in follows right away.
/// Velvet has no login form of its own and never sees a password.
final class TrackerSignIn {
    /// - Parameter addAnother: uses a throw-away web session so a second account can be chosen.
    func start(_ service: TrackerInfo, from host: UIViewController, addAnother: Bool = false,
               completion: @escaping (TrackerAccount) -> Void) {
        guard service.available else {
            host.showError(VelvetError.Auth(message: service.unavailableReason ?? "\(service.name) sign-in is not available."),
                           title: "Cannot connect \(service.name)")
            return
        }
        if service.needsProvisioning, let text = service.provisionUrl, let url = URL(string: text),
           url.scheme?.lowercased() == "https" {
            let login = TrackerWebLoginViewController(service: service, startURL: url, flow: .provision,
                                                      ephemeral: false, onConnected: completion)
            login.onProvisioned = { [weak self, weak host] in
                guard let self, let host,
                      let fresh = (try? core.trackerServices())?.first(where: { $0.id == service.id }),
                      !fresh.needsProvisioning else { return }
                self.start(fresh, from: host, addAnother: addAnother, completion: completion)
            }
            let nav = UINavigationController(rootViewController: login)
            nav.modalPresentationStyle = .fullScreen
            host.present(nav, animated: true)
            return
        }
        do {
            let request = try core.trackerBeginAuth(service: service.id)
            guard let url = URL(string: request.url), url.scheme?.lowercased() == "https" else {
                throw VelvetError.Auth(message: "The sign-in page of \(service.name) is not available.")
            }
            let flow: TrackerWebLoginViewController.Flow = service.auth == .webSession
                ? .webSession
                : .oauth(callbackScheme: request.callbackScheme)
            let login = TrackerWebLoginViewController(service: service, startURL: url, flow: flow,
                                                      ephemeral: addAnother, onConnected: completion)
            let nav = UINavigationController(rootViewController: login)
            nav.modalPresentationStyle = .fullScreen
            host.present(nav, animated: true)
        } catch {
            host.showError(error, title: "Cannot connect \(service.name)")
        }
    }
}
