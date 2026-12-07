"""Convert user settings into display options at editor startup."""


def resolve_theme(settings):
    theme = settings.get("theme")
    if theme is None:
        return "system"
    if theme == "":
        return "light"
    return theme


def display_options(settings):
    return {"theme": resolve_theme(settings)}
