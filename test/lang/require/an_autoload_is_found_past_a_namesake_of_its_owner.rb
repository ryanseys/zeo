# `Doc::Utils::Settings` read from inside `Doc::Converter`, which has a `Doc`
# of its own. The path of the class being read is absolute, so the owner of
# its `autoload` cannot be looked up again from the reader's scope: that found
# `Doc::Converter::Doc`, no `Utils` in it, and never ran the target.
# kramdown's `Kramdown::Converter::Kramdown` is the case.

module Doc
  module Utils
    autoload :Settings, "#{__dir__}/an_autoload_is_found_past_a_namesake_of_its_owner/settings"
  end

  module Converter
    autoload :Doc, "#{__dir__}/an_autoload_is_found_past_a_namesake_of_its_owner/doc"
    extend ::Doc::Utils::Settings
    p setting(:engine)
    p ::Doc::Utils::Settings::PREFIX
  end
end
p Doc::Converter::Doc.new.name
__END__
"set engine"
"set"
"inner"
