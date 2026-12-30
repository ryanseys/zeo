# The native half first -- CRuby's loader idiom (`ext/json/lib/json.rb` reaches
# its C parser and generator the same way, through `json/ext`). It holds four
# private primitives, `JSON.__parse` and `JSON.__generate` and the two that only
# check their options; everything a program sees is here, and follows the gem's
# own `json/common.rb` and `json/ext.rb`.
require "json.so"

module JSON
  # The bundled gem's own version, which programs branch on.
  VERSION = "3.3.2"

  # The three non-finite values the parser answers under `allow_nan:`, and
  # what a program compares a parsed result against.
  NaN = Float::NAN
  Infinity = Float::INFINITY
  MinusInfinity = -Infinity

  # CRuby's hierarchy. Defined here in Ruby rather than in the native half
  # because a feature-gated native class cannot register a constructible
  # exception -- see ext/strscan/lib/strscan.rb.
  #
  # `NestingError` sits under ParserError, so `rescue JSON::ParserError`
  # catches a too-deep parse -- and the GENERATOR raises it too, which is
  # what a cycle reports.
  class JSONError < StandardError; end

  # `line`, `column` and the path's segments are set by the native parser.
  class ParserError < JSONError
    attr_reader :line

    attr_reader :column

    def json_path
      return @json_path if String === @json_path

      if Array === @json_path
        path = build_json_path(@json_path)
        @json_path = path unless frozen?
        return path
      end
    end

    private

    def build_json_path(segments)
      error = false
      path = segments.filter_map do |segment|
        next if error

        case segment
        when Integer
          "[#{segment}]"
        when String, Symbol
          segment = segment.to_s
          if !segment.valid_encoding?
            segment = segment.b.gsub(/["\\]/n, { '"' => '\\"', '\\' => '\\\\' }).force_encoding(Encoding::UTF_8)
            %{["#{segment}"]}
          elsif segment.match?(/\A[a-zA-Z\$\_][a-zA-Z\$\_0-9]*\z/)
            ".#{segment}"
          else
            segment = segment.gsub(/["\\]/, { '"' => '\\"', '\\' => '\\\\' })
            %{["#{segment}"]}
          end
        else
          error = true
          nil
        end
      end.join
      "$#{path}".freeze
    end
  end

  class NestingError < ParserError; end

  class GeneratorError < JSONError
    attr_reader :invalid_object

    def initialize(message, invalid_object = nil)
      super(message)
      @invalid_object = invalid_object
    end

    def detailed_message(...)
      super_message = defined?(super) ? super : message

      if @invalid_object.nil?
        super_message
      else
        inspect = @invalid_object.inspect
        unless Encoding.compatible?(super_message, inspect)
          inspect = begin
            inspect.encode(super_message.encoding, invalid: :replace, undef: :replace)
          rescue EncodingError
            inspect.b.inspect
          end
        end
        "#{super_message}\nInvalid object: #{inspect}"
      end
    end
  end

  # Text spliced into the output VERBATIM, whatever the layout options say.
  # A fragment is not re-indented -- that is the point of it.
  Fragment = Struct.new(:json) do
    def initialize(json)
      unless string = String.try_convert(json)
        raise TypeError, "no implicit conversion of #{json.class} into String"
      end

      super(string)
    end

    def to_json(state = nil, *)
      json
    end
  end

  # `object_class:` and `array_class:` are an `on_load:` that rebuilds each
  # container in the class asked for.
  module ParserOptions
    class << self
      def on_load(on_load, object_class, array_class)
        on_load = object_class_proc(object_class, on_load) if object_class
        on_load = array_class_proc(array_class, on_load) if array_class
        on_load
      end

      private

      def object_class_proc(object_class, on_load)
        ->(obj) do
          if Hash === obj
            object = object_class.new
            obj.each { |k, v| object[k] = v }
            object.freeze if obj.frozen?
            obj = object
          end
          on_load.nil? ? obj : on_load.call(obj)
        end
      end

      def array_class_proc(array_class, on_load)
        ->(obj) do
          if Array === obj
            array = array_class.new
            obj.each { |v| array << v }
            array.freeze if obj.frozen?
            obj = array
          end
          on_load.nil? ? obj : on_load.call(obj)
        end
      end
    end
  end

  private_constant :ParserOptions

  module Ext
    class << self
      def valid_encoding?(str)
        str.ascii_only? || (str.encoding == Encoding::UTF_8 && str.valid_encoding?)
      end

      def coerce_key(key, strict, as_json)
        return key.to_s unless strict

        as_json_called = false

        if as_json && !(String === key || Symbol === key)
          key = as_json.call(key, true)
          as_json_called = true
        end

        if Symbol === key
          key = key.to_s
        end

        unless String === key
          raise GeneratorError.new("#{key.class} not allowed as object key in JSON", key)
        end

        unless valid_encoding?(key)
          if as_json_called
            raise GeneratorError.new("source sequence is illegal/malformed utf-8", key)
          end

          if as_json
            key = as_json.call(key, true)
            unless String === key
              raise GeneratorError.new("#{key.class} not allowed as object key in JSON", key)
            end
          elsif key.encoding != Encoding::UTF_8
            begin
              key = key.encode(Encoding::UTF_8)
            rescue EncodingError => error
              raise GeneratorError.new(error.message, key)
            end
          end

          unless Ext.valid_encoding?(key)
            raise GeneratorError.new("source sequence is illegal/malformed utf-8", key)
          end
        end

        key
      end

      def on_duplicate_key(hash, strict, as_json)
        set = {}
        hash.each_key do |key|
          key = coerce_key(key, strict, as_json)
          if set[key]
            raise GeneratorError.new("detected duplicate key #{key.inspect}", key)
          else
            set[key] = true
          end
        end
      end
    end

    # A parse's options, checked once and used as often as asked.
    class ParserConfig
      def initialize(opts)
        JSON.__send__(:__parse_options, opts)
        @options = opts.nil? ? nil : opts.dup.freeze
      end

      def parse(source)
        JSON.__send__(:__parse, source, @options)
      end
    end

    class Parser
      Config = ParserConfig

      def self.parse(source, opts = nil)
        JSON.__send__(:__parse, source, opts)
      end

      def initialize(source, opts = nil)
        @source = source
        @config = Config.new(opts)
      end

      def source
        @source.dup
      end

      def parse
        @config.parse(@source)
      end
    end

    module Generator
      # The generator's option bag. CRuby's is a C struct with accessors; the
      # options travel to the native generator as an ordinary Hash, so this is a
      # plain object that remembers them and can generate with them.
      class State
        # What `to_json(state)` calls to normalize whatever it was handed: a
        # State passes through unchanged (identity, not a copy), a Hash becomes
        # one, and anything else -- `nil` included -- gets the defaults.
        def self.from_state(opts)
          case opts
          when self then opts
          when Hash then new(opts)
          else State.new
          end
        end

        def self.generate(obj, opts, io)
          text = JSON.__send__(:__generate, obj, opts, true)
          return text if io.nil?

          io.write(text)
          io
        end

        def self._generate_no_fallback(obj, opts, _io)
          JSON.__send__(:__generate, obj, opts, false)
        end

        # The transform `sort_keys: true` stands for.
        DEFAULT_SORT = ->(hash) { hash.sort.to_h }
        private_constant :DEFAULT_SORT

        class << self
          private

          def __default_sort = DEFAULT_SORT

          def __rfc8785_sort(hash, strict, as_json)
            converted = hash.transform_keys { |k| Ext.coerce_key(k, strict, as_json) }

            if converted.size < hash.size
              Ext.on_duplicate_key(hash, strict, as_json)
            end

            converted.sort_by { |k,| k.encode(Encoding::UTF_16) }.to_h
          end

          def __rfc8785_number(num)
            if Integer === num
              if num > Float::MAX || num < -Float::MAX
                raise GeneratorError.new("Integer out of range for RFC 8785", num)
              end
              num = num.to_f
            end
            if num.zero?
              "0"
            else
              if num < 0
                num, sign = -num, '-'
              end
              native_rep = num.to_s
              decimal, exponential = native_rep.split('e')
              exp_val = exponential.to_i
              exponential = exp_val > 0 ? ('+' + exp_val.to_s) : exp_val.to_s

              integral, fractional = decimal.split('.')
              fractional = fractional.sub(/0+$/, '')  # Remove trailing zeros

              if exp_val > 0 && exp_val < 21
                while exp_val > 0
                  integral += fractional.to_s[0] || '0'
                  fractional = fractional.to_s[1..-1]
                  exp_val -= 1
                end
                exponential = nil
              elsif exp_val == 0
                exponential = nil
              elsif exp_val < 0 && exp_val > -7
                fractional, integral, exponential = integral + fractional.to_s, '0', nil
                fractional = ("0" * (-exp_val - 1)) + fractional
              end

              fractional = nil if fractional.to_s.empty?
              sign.to_s + integral + (fractional ? ".#{fractional}" : '') + (exponential ? "e#{exponential}" : '')
            end
          end
        end

        attr_reader :indent, :space, :space_before, :object_nl, :array_nl,
                    :as_json, :max_nesting, :script_safe, :strict, :depth,
                    :buffer_initial_length, :sort_keys

        def initialize(opts = nil)
          @indent = @space = @space_before = @object_nl = @array_nl = ""
          @allow_nan = @ascii_only = @script_safe = @strict = false
          @allow_duplicate_key = @rfc8785 = false
          @as_json = @sort_keys = false
          @max_nesting = 100
          @depth = 0
          @buffer_initial_length = 1024
          configure(opts) if opts && !opts.empty?
        end

        def configure(opts)
          unless opts.is_a?(Hash)
            if opts.respond_to?(:to_hash)
              opts = opts.to_hash
            elsif opts.respond_to?(:to_h)
              opts = opts.to_h
            else
              raise TypeError, "can't convert #{opts.class} into Hash"
            end
          end
          JSON.__send__(:__generate_options, opts)
          opts.each { |name, value| __set(name, value) }
          self
        end
        alias merge configure

        %i[indent space space_before object_nl array_nl max_nesting depth
           buffer_initial_length ascii_only allow_nan script_safe strict
           rfc8785 as_json sort_keys].each do |name|
          define_method(:"#{name}=") do |value|
            JSON.__send__(:__generate_options, { name => value })
            __set(name, value)
          end
        end

        def allow_nan? = @allow_nan
        def ascii_only? = @ascii_only
        def script_safe? = @script_safe
        def strict? = @strict
        def rfc8785? = @rfc8785

        # True whenever a nesting limit is in force -- `max_nesting: 0` turns the
        # limit off, and the circular check with it.
        def check_circular? = @max_nesting != 0

        def generate(obj, io = nil)
          State.generate(obj, to_h, io)
        end

        def _generate_no_fallback(obj)
          State._generate_no_fallback(obj, to_h, nil)
        end

        def to_h
          {
            indent: indent,
            space: space,
            space_before: space_before,
            object_nl: object_nl,
            array_nl: array_nl,
            as_json: as_json,
            allow_nan: allow_nan?,
            ascii_only: ascii_only?,
            max_nesting: max_nesting,
            script_safe: script_safe?,
            strict: strict?,
            depth: depth,
            buffer_initial_length: buffer_initial_length,
            sort_keys: sort_keys,
            rfc8785: rfc8785?,
            allow_duplicate_key: allow_duplicate_key?,
          }
        end
        alias to_hash to_h

        private

        def allow_duplicate_key? = @allow_duplicate_key

        # The caller has had the native half check `value` already.
        def __set(name, value)
          case name
          when :indent, :space, :space_before, :object_nl, :array_nl
            value = value ? value.dup.freeze : ""
          when :max_nesting, :depth
            value = value ? value.to_int : 0
          when :buffer_initial_length
            return value unless value.positive?
          when :as_json
            value = value ? value.to_proc : false
          when :sort_keys
            value = DEFAULT_SORT if value == true
            value ||= false
          else
            value = value ? true : false
          end
          instance_variable_set(:"@#{name}", value)
        end
      end
    end
  end

  Parser = Ext::Parser
  State = Ext::Generator::State
  @parser = Parser
  @generator = Ext::Generator
  @state = State

  class << self
    def [](object, opts = nil)
      opts ||= {}.freeze

      if object.is_a?(String)
        return JSON.parse(object, **opts)
      elsif object.respond_to?(:to_str)
        str = object.to_str
        if str.is_a?(String)
          return JSON.parse(str, **opts)
        end
      end

      JSON.generate(object, opts)
    end

    attr_reader :parser, :generator
    attr_accessor :state

    def parser=(parser)
      @parser = parser
      remove_const :Parser if const_defined?(:Parser, false)
      const_set :Parser, parser
    end

    def generator=(generator)
      @generator = generator
      self.state = generator::State
      remove_const :State if const_defined?(:State, false)
      const_set :State, state
    end

    private

    def on_mixed_keys_hash(hash)
      set = {}
      hash.each_key do |key|
        key_str = key.to_s

        if set[key_str]
          raise GeneratorError, "detected duplicate key #{key_str.inspect} in #{hash.inspect}"
        else
          set[key_str] = true
        end
      end
    end
  end

  module_function

  def parse(source, on_load: nil, object_class: nil, array_class: nil, **options)
    if object_class || array_class
      on_load = ParserOptions.on_load(on_load, object_class, array_class)
    end

    options[:on_load] = on_load if on_load
    Parser.parse(source, options)
  end

  def parse!(source, **options)
    parse(source, max_nesting: false, allow_nan: true, **options)
  end

  def load_file(filespec, **options)
    parse(File.read(filespec, encoding: Encoding::UTF_8), **options)
  end

  def load_file!(filespec, **options)
    parse!(File.read(filespec, encoding: Encoding::UTF_8), **options)
  end

  def generate(obj, opts = nil)
    if State === opts
      opts.generate(obj)
    else
      State.generate(obj, opts.frozen? ? opts : opts.dup, nil)
    end
  end

  PRETTY_GENERATE_OPTIONS = {
    indent: '  ',
    space: ' ',
    object_nl: "\n",
    array_nl: "\n",
  }.freeze
  private_constant :PRETTY_GENERATE_OPTIONS

  def pretty_generate(obj, opts = nil)
    return opts.generate(obj) if State === opts

    options = PRETTY_GENERATE_OPTIONS

    if opts
      unless opts.is_a?(Hash)
        if opts.respond_to? :to_hash
          opts = opts.to_hash
        elsif opts.respond_to? :to_h
          opts = opts.to_h
        else
          raise TypeError, "can't convert #{opts.class} into Hash"
        end
      end

      options = options.merge(opts)
    end

    State.generate(obj, options, nil)
  end

  def unsafe_load(source, proc = nil, **options)
    load(source, proc, max_nesting: false, **options)
  end

  def load(source, proc = nil, allow_blank: true, **options)
    unless source.is_a?(String)
      if source.respond_to? :to_str
        source = source.to_str
      elsif source.respond_to? :read
        source = source.read
      elsif source.respond_to? :to_io
        source = source.to_io.read
      end
    end

    if allow_blank && (source.nil? || (String === source && source.empty?))
      source = 'null'
    end

    if proc
      parse(source, allow_nan: true, on_load: proc.to_proc, **options)
    else
      parse(source, allow_nan: true, **options)
    end
  end

  def dump(obj, anIO = nil, _deprecated_limit = nil, kwargs = nil)
    if kwargs.nil?
      if _deprecated_limit.nil?
        if anIO.is_a?(Hash)
          kwargs = anIO
          anIO = nil
        end
      elsif _deprecated_limit.is_a?(Hash)
        kwargs = _deprecated_limit
        _deprecated_limit = nil
      end
    end

    unless anIO.nil? || anIO.respond_to?(:write)
      if anIO.respond_to?(:to_io)
        anIO = anIO.to_io
      elsif _deprecated_limit.nil?
        anIO, _deprecated_limit = nil, anIO
      end
    end

    opts = {
      allow_nan: !(kwargs && kwargs[:rfc8785]),
    }
    opts[:max_nesting] = _deprecated_limit if _deprecated_limit
    opts.merge!(kwargs) if kwargs

    State.generate(obj, opts, anIO)
  end

  class Coder
    PARSER_OPTIONS = %i(
      max_nesting
      allow_nan
      allow_trailing_comma
      allow_comments
      allow_control_characters
      allow_invalid_escape
      symbolize_names
      freeze
      allow_duplicate_key
      decimal_class
    ).freeze
    private_constant :PARSER_OPTIONS

    EXCLUDED_GENERATOR_OPTIONS = (PARSER_OPTIONS - %i(
      max_nesting
      allow_nan
      allow_duplicate_key
    )).freeze
    private_constant :EXCLUDED_GENERATOR_OPTIONS

    def initialize(object_class: nil, array_class: nil, on_load: nil, strict: true, **options, &as_json)
      raise ArgumentError, "JSON::Coder requires strict mode" unless strict

      if object_class || array_class
        on_load = ParserOptions.on_load(on_load, object_class, array_class)
      end
      parser_options = options.slice(*PARSER_OPTIONS)
      parser_options[:on_load] = on_load if on_load
      @parser_config = Ext::Parser::Config.new(parser_options).freeze

      generator_options = options.reject { |k, _| EXCLUDED_GENERATOR_OPTIONS.include?(k) }
      @state = State.new(
        **generator_options,
        strict: true,
        as_json: as_json || generator_options[:as_json],
      ).freeze
    end

    def dump(object, io = nil)
      @state.generate(object, io)
    end
    alias_method :generate, :dump

    def load(source)
      @parser_config.parse(source)
    end
    alias_method :parse, :load

    def load_file(path)
      load(File.read(path, encoding: Encoding::UTF_8))
    end
  end

  module GeneratorMethods
    def to_json(state = nil, *)
      obj = case self
      when nil, false, true, Integer, Float, Array, Hash
        self
      else
        "#{self}"
      end

      if state.nil?
        JSON::State._generate_no_fallback(obj, nil, nil)
      else
        JSON::State.from_state(state)._generate_no_fallback(obj)
      end
    end
  end
end

module ::Kernel
  private

  def JSON(object, opts = nil)
    JSON[object, opts]
  end
end

# `require "json"` gives every object a `#to_json`.
class Object
  include JSON::GeneratorMethods
end
