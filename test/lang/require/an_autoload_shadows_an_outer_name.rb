# An `autoload` occupies its constant from the moment it is declared, so the
# lexical search for a mixin or a superclass stops there and loads the file.
# A name of the same spelling further out is never reached.
#
# i18n is the case: `include Base` in `I18n::Backend::Simple` means the
# `I18n::Backend::Base` that `backend.rb` autoloads, and zeo mixed in the
# `I18n::Base` two scopes out. Each file here is reached only through its
# autoload, and `derived` and `simple` are walked before the names they use.

module App
  module Base; def where = "outer module"; end
  class Root; def where = "outer class"; end

  module Backend
    autoload :Base, "#{__dir__}/an_autoload_shadows_an_outer_name/z_base"
    autoload :Root, "#{__dir__}/an_autoload_shadows_an_outer_name/z_root"
    autoload :Derived, "#{__dir__}/an_autoload_shadows_an_outer_name/derived"
    autoload :Simple, "#{__dir__}/an_autoload_shadows_an_outer_name/simple"
  end
end

p App::Backend::Simple.new.where
p App::Backend::Simple.ancestors.first(3)
p App::Backend::Derived.new.where
p App::Backend::Derived.superclass
__END__
"backend module"
[App::Backend::Simple, App::Backend::Simple::Implementation, App::Backend::Base]
"backend class"
App::Backend::Root
