import UIKit

/// Renders the filters an extension provides (text, checkbox, select, multi-select, tri-state, sort),
/// keeps the choice per source and hands it back to the Browse list.
final class FiltersViewController: UITableViewController {
    private struct Row { let filter: Filter; let option: FilterOption?; let isDirection: Bool }

    private let sourceID: String
    private let filters: [Filter]
    private var selections: [String: FilterSelection]
    private var rows: [[Row]] = []
    var onApply: (([FilterSelection]) -> Void)?

    init(sourceID: String, filters: [Filter], selections: [FilterSelection]) {
        self.sourceID = sourceID
        self.filters = filters
        self.selections = Dictionary(selections.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        super.init(style: .insetGrouped)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Filters"
        navigationItem.leftBarButtonItem = UIBarButtonItem(title: "Reset", style: .plain, target: self, action: #selector(reset))
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Apply", style: .done, target: self, action: #selector(apply))
        tableView.keyboardDismissMode = .onDrag
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        rebuild()
    }

    private func rebuild() {
        rows = filters.compactMap { f in
            switch f.kind {
            case .header: return nil
            case .text, .checkbox, .select, .multiSelect: return [Row(filter: f, option: nil, isDirection: false)]
            case .triState: return f.options.map { Row(filter: f, option: $0, isDirection: false) }
            case .sort: return [Row(filter: f, option: nil, isDirection: false), Row(filter: f, option: nil, isDirection: true)]
            }
        }
        tableView.reloadData()
    }

    private var visibleFilters: [Filter] { filters.filter { $0.kind != .header } }

    @objc private func reset() {
        selections = [:]
        rebuild()
    }

    @objc private func apply() {
        view.endEditing(true)
        let list = Array(selections.values).filter { !$0.values.isEmpty || !$0.excluded.isEmpty }
        do { try core.saveFilters(sourceId: sourceID, selections: list) } catch { showError(error); return }
        onApply?(list)
        dismiss(animated: true)
    }

    // MARK: Values (an unset filter shows the extension's default)

    private func current(_ f: Filter) -> FilterSelection {
        selections[f.id] ?? FilterSelection(
            id: f.id,
            values: f.defaultValue.map { [$0] } ?? [],
            excluded: [],
            ascending: f.defaultAscending)
    }

    private func set(_ sel: FilterSelection) { selections[sel.id] = sel }

    private func summary(_ f: Filter) -> String {
        let s = current(f)
        let name = { (v: String) in f.options.first { $0.value == v }?.name ?? v }
        switch f.kind {
        case .select, .sort: return s.values.first.map(name) ?? "Any"
        case .multiSelect: return s.values.isEmpty ? "Any" : s.values.map(name).joined(separator: ", ")
        default: return ""
        }
    }

    // MARK: Table

    override func numberOfSections(in tableView: UITableView) -> Int { rows.count }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { rows[section].first?.filter.name }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { rows[section].count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let row = rows[indexPath.section][indexPath.row]
        let f = row.filter
        let sel = current(f)
        var config = UIListContentConfiguration.valueCell()
        cell.accessoryView = nil
        cell.accessoryType = .none
        cell.selectionStyle = .default
        switch f.kind {
        case .text:
            config.text = nil
            let field = UITextField()
            field.placeholder = f.name
            field.text = sel.values.first
            field.clearButtonMode = .whileEditing
            field.addTarget(self, action: #selector(textChanged(_:)), for: .editingChanged)
            field.accessibilityIdentifier = f.id
            field.frame = CGRect(x: 0, y: 0, width: 280, height: 30)
            cell.accessoryView = field
            cell.selectionStyle = .none
            config.text = f.name
        case .checkbox:
            config.text = f.name
            let toggle = UISwitch()
            toggle.isOn = sel.values.contains("1")
            toggle.accessibilityIdentifier = f.id
            toggle.addTarget(self, action: #selector(checkboxChanged(_:)), for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        case .select, .multiSelect:
            config.text = f.name
            config.secondaryText = summary(f)
            cell.accessoryType = .disclosureIndicator
        case .sort:
            if row.isDirection {
                config.text = "Ascending"
                let toggle = UISwitch()
                toggle.isOn = sel.ascending
                toggle.accessibilityIdentifier = f.id
                toggle.addTarget(self, action: #selector(directionChanged(_:)), for: .valueChanged)
                cell.accessoryView = toggle
                cell.selectionStyle = .none
            } else {
                config.text = "Sort by"
                config.secondaryText = summary(f)
                cell.accessoryType = .disclosureIndicator
            }
        case .triState:
            let option = row.option!
            config.text = option.name
            if sel.values.contains(option.value) {
                cell.accessoryView = UIImageView(image: UIImage(systemName: "checkmark.circle.fill"))
            } else if sel.excluded.contains(option.value) {
                let x = UIImageView(image: UIImage(systemName: "xmark.circle.fill"))
                x.tintColor = .systemRed
                cell.accessoryView = x
            }
        case .header: break
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let row = rows[indexPath.section][indexPath.row]
        let f = row.filter
        var sel = current(f)
        switch f.kind {
        case .select, .sort:
            if row.isDirection { return }
            pickOptions(f, multiple: false)
        case .multiSelect:
            pickOptions(f, multiple: true)
        case .triState:
            // none → included → excluded → none
            let v = row.option!.value
            if sel.values.contains(v) {
                sel.values.removeAll { $0 == v }; sel.excluded.append(v)
            } else if sel.excluded.contains(v) {
                sel.excluded.removeAll { $0 == v }
            } else {
                sel.values.append(v)
            }
            set(sel)
            tableView.reloadRows(at: [indexPath], with: .none)
        default: break
        }
    }

    private func pickOptions(_ f: Filter, multiple: Bool) {
        let sheet = UIAlertController(title: f.name, message: nil, preferredStyle: .actionSheet)
        let sel = current(f)
        if !multiple {
            sheet.addAction(UIAlertAction(title: "Any", style: .default) { [weak self] _ in
                var s = sel; s.values = []; self?.set(s); self?.rebuild()
            })
        } else {
            sheet.addAction(UIAlertAction(title: "Clear", style: .destructive) { [weak self] _ in
                var s = sel; s.values = []; self?.set(s); self?.rebuild()
            })
        }
        for option in f.options {
            let chosen = sel.values.contains(option.value)
            let title = (chosen ? "✓ " : "") + option.name
            sheet.addAction(UIAlertAction(title: title, style: .default) { [weak self] _ in
                var s = sel
                if multiple {
                    if chosen { s.values.removeAll { $0 == option.value } } else { s.values.append(option.value) }
                } else {
                    s.values = [option.value]
                }
                self?.set(s)
                self?.rebuild()
                if multiple { self?.pickOptions(f, multiple: true) }   // keep the list open for more choices
            })
        }
        sheet.addAction(UIAlertAction(title: "Done", style: .cancel))
        sheet.popoverPresentationController?.sourceView = view
        present(sheet, animated: true)
    }

    // MARK: Controls

    @objc private func textChanged(_ sender: UITextField) {
        guard let id = sender.accessibilityIdentifier else { return }
        let text = sender.text?.trimmingCharacters(in: .whitespaces) ?? ""
        set(FilterSelection(id: id, values: text.isEmpty ? [] : [text], excluded: [], ascending: false))
    }

    @objc private func checkboxChanged(_ sender: UISwitch) {
        guard let id = sender.accessibilityIdentifier else { return }
        set(FilterSelection(id: id, values: sender.isOn ? ["1"] : [], excluded: [], ascending: false))
    }

    @objc private func directionChanged(_ sender: UISwitch) {
        guard let id = sender.accessibilityIdentifier, let f = filters.first(where: { $0.id == id }) else { return }
        var s = current(f)
        s.ascending = sender.isOn
        set(s)
    }
}
