// The controller of every generated plugin settings page (ADR 0061),
// loaded by jellyfin-web for `data-controller="__plugin/<page>.js"`.
// Fields carry `data-setting` (the configuration key) and `data-kind`
// (the setting's type); the page carries `data-plugin-id`.
export default function (view) {
    const pluginId = view.getAttribute('data-plugin-id');
    const form = view.querySelector('form');
    const fields = () => form.querySelectorAll('[data-setting]');

    view.addEventListener('viewshow', () => {
        Dashboard.showLoadingMsg();
        ApiClient.getPluginConfiguration(pluginId).then((configuration) => {
            for (const field of fields()) {
                const value = configuration[field.getAttribute('data-setting')];
                switch (field.getAttribute('data-kind')) {
                    case 'Boolean':
                        field.checked = value === true;
                        break;
                    case 'StringList':
                        field.value = Array.isArray(value) ? value.join('\n') : '';
                        break;
                    default:
                        field.value = value === undefined || value === null ? '' : String(value);
                }
            }
            Dashboard.hideLoadingMsg();
        }, () => Dashboard.hideLoadingMsg());
    });

    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const configuration = {};
        for (const field of fields()) {
            const name = field.getAttribute('data-setting');
            switch (field.getAttribute('data-kind')) {
                case 'Boolean':
                    configuration[name] = field.checked;
                    break;
                case 'Integer':
                case 'Number':
                    // Left out when empty: the setting's default.
                    if (field.value.trim() !== '') configuration[name] = Number(field.value);
                    break;
                case 'StringList':
                    // One entry per line; empty lines dropped.
                    configuration[name] = field.value
                        .split('\n')
                        .filter((entry) => entry.trim() !== '');
                    break;
                default:
                    configuration[name] = field.value;
            }
        }
        Dashboard.showLoadingMsg();
        ApiClient.updatePluginConfiguration(pluginId, configuration).then(
            Dashboard.processPluginConfigurationUpdateResult,
            (response) => {
                // The 400's problems name each value refused.
                const problems = response && typeof response.json === 'function'
                    ? response.json().then((body) => Object.values(body.errors || {}).flat(), () => [])
                    : Promise.resolve([]);
                problems.then((list) => {
                    Dashboard.hideLoadingMsg();
                    const message = [view.getAttribute('data-refused'), ...list].join('\n');
                    Dashboard.alert({ message });
                });
            });
        return false;
    });
}
