// jsdom lacks scrollTo/clipboard bits the app touches.
Element.prototype.scrollTo = () => {};
