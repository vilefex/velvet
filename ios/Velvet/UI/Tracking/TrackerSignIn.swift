import AuthenticationServices
import UIKit

/// Signs the user in to a tracker the way the service itself offers it:
/// * OAuth services (MAL, AniList, MangaBaka, Shikimori, Bangumi, Hikka) open the service's own login
///   page in `ASWebAuthenticationSession`; the `velvet://auth/<service>` callback brings the user back
///   and the core checks `state`, runs PKCE and exchanges / refreshes the tokens.
/// * Kitsu and MangaUpdates have no browser sign-in. Their official API takes a username and password,
///   which are sent to that service only; just the resulting token is kept (iOS Keychain).
final class TrackerSignIn: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?
    private weak var host: UIViewController?

    /// - Parameter addAnother: starts the browser without the shared login cookies so a second account
    ///   can be chosen.
    func start(_ service: TrackerInfo, from host: UIViewController, addAnother: Bool = false,
               completion: @escaping (TrackerAccount) -> Void) {
        self.host = host
        guard service.available else {
            host.showError(VelvetError.Auth(message: service.unavailableReason ?? "\(service.name) sign-in is not available."),
                           title: "Cannot connect \(service.name)")
            return
        }
        switch service.auth {
        case .password: passwordLogin(service, completion)
        case .oAuthCode, .oAuthImplicit, .reference: browserLogin(service, addAnother: addAnother, completion)
        }
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        host?.view.window ?? ASPresentationAnchor()
    }

    private func browserLogin(_ s: TrackerInfo, addAnother: Bool, _ completion: @escaping (TrackerAccount) -> Void) {
        do {
            let request = try core.trackerBeginAuth(service: s.id)
            guard let url = URL(string: request.url) else { return }
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: request.callbackScheme) { [weak self] callback, error in
                Task { @MainActor in
                    guard let self else { return }
                    self.session = nil
                    if let error = error as? ASWebAuthenticationSessionError, error.code == .canceledLogin { return }
                    if let error { self.host?.showError(error, title: "Sign-in failed"); return }
                    guard let callback else { return }
                    do {
                        let account = try await core.trackerCompleteAuth(service: s.id, callbackUrl: callback.absoluteString)
                        completion(account)
                    } catch {
                        self.host?.showError(error, title: "Sign-in failed")
                    }
                }
            }
            session.presentationContextProvider = self
            session.prefersEphemeralWebBrowserSession = addAnother
            self.session = session
            if !session.start() {
                self.session = nil
                host?.showError(VelvetError.Auth(message: "The sign-in page could not be opened."), title: "Sign-in failed")
            }
        } catch {
            host?.showError(error, title: "Cannot connect \(s.name)")
        }
    }

    private func passwordLogin(_ s: TrackerInfo, _ completion: @escaping (TrackerAccount) -> Void) {
        let alert = UIAlertController(
            title: "Sign in to \(s.name)",
            message: "\(s.name) has no browser sign-in for apps. Your password is sent to \(s.name) only and is not stored; Velvet keeps the session token in the Keychain.",
            preferredStyle: .alert)
        alert.addTextField {
            $0.placeholder = "Username or e-mail"
            $0.autocapitalizationType = .none
            $0.autocorrectionType = .no
            $0.textContentType = .username
        }
        alert.addTextField {
            $0.placeholder = "Password"
            $0.isSecureTextEntry = true
            $0.textContentType = .password
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Sign in", style: .default) { [weak self] _ in
            let user = alert.textFields?[0].text ?? "", pass = alert.textFields?[1].text ?? ""
            Task { @MainActor in
                do {
                    completion(try await core.trackerLoginPassword(service: s.id, username: user, password: pass))
                } catch {
                    self?.host?.showError(error, title: "Sign-in failed")
                }
            }
        })
        host?.present(alert, animated: true)
    }
}
